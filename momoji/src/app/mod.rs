mod diff_mode;
mod display;
mod keyboard;
mod menu;
mod outline;
mod persistence;
mod recovery;
mod timers;
mod workspace;

use display::DisplayState;
use persistence::PersistenceState;

pub use persistence::{FlushResult, PersistenceOutcome};

use crate::bluetooth::{BluetoothService, BtCommand};
use crate::config::AppConfig;
use crate::hardware::DeviceState;
use crate::ime::JapaneseImeController;
use crate::input::KeyboardLifecycle;
use crate::render::SwashFontEngine;
use crate::ui::{CandidateBarLayout, MenuTab};
use crate::writer::{
    DraftRepository, ParagraphTree, PhantomDeletionGap, RecoveryCandidate, RecoveryKind,
    WalReconcileEvent, WriterDocumentBuffer,
};

pub use workspace::{
    DiffCache, DocumentId, DocumentState, OutlineState, PaneDrawStamp, PaneId, PaneState, Workspace,
};

/// Short status-bar notice shown when an edit is blocked on a read-only
/// document (Phase 4A).
pub(super) const READ_ONLY_NOTICE: &str = "読み取り専用のため編集できません";
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub(super) const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(30);
pub(super) const DISPLAY_RETRY_BACKOFFS_MS: &[u64] = &[100, 250, 500];
const DELETE_REFLOW_DELAY: Duration = Duration::from_millis(400);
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
    /// Phase 4C `[ 原稿 ]` menu flag: when on, tapping a draft row opens
    /// it in the Secondary pane instead of the active pane.
    pub menu_open_draft_in_secondary: bool,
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
    pub(super) status_notice: Option<(String, Instant)>,
    pub(super) pending_recoveries: Vec<RecoveryCandidate>,
    pub(super) sim_time_offset: Duration,
    display: DisplayState,
    persistence: PersistenceState,
    workspace: Workspace,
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
            menu_open_draft_in_secondary: false,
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
            status_notice: wal_notice.map(|msg| (msg, Instant::now() + NOTICE_DURATION)),
            pending_recoveries,
            sim_time_offset: Duration::ZERO,
            display: DisplayState::new(lw, lh, native_w, native_h),
            persistence: PersistenceState::new(config_path, last_saved_config),
            workspace: Workspace::new(documents, [primary_pane, secondary_pane]),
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

    /// Anti-split-brain open: returns the existing `DocumentId` when the
    /// draft is already open in any pane, otherwise loads it from disk and
    /// registers a new document. An already-open document is reused
    /// as-is: the `read_only` request must never silently lock a writable
    /// document the user may already be editing (review P1-5); the flag
    /// only applies to freshly loaded documents.
    pub(super) fn load_or_open_document(
        &mut self,
        draft_id: &str,
        read_only: bool,
    ) -> Option<DocumentId> {
        if let Some(existing) = self.document_by_draft_id(draft_id) {
            return Some(existing.id);
        }
        let rec = self.drafts.load_draft_tree(draft_id)?;
        Some(self.create_document_state_from_tree(rec.summary.id, rec.tree, false, read_only, None))
    }

    fn update_last_draft_config(&mut self) {
        let primary_id = self.primary_document().draft_id.clone();
        self.update_config(|config| config.last_draft_id = Some(primary_id));
    }

    /// Opens `draft_id` in the given pane (flushing all dirty documents
    /// first). Reuses the shared document instance when the draft is
    /// already open in the other pane. Returns false when the pre-switch
    /// flush or the load fails.
    pub fn set_pane_document(&mut self, pane_id: PaneId, draft_id: &str, read_only: bool) -> bool {
        self.clear_phantom_gap();
        if self.flush_before_transition("SetPaneDocument").is_none() {
            return false;
        }
        let Some(document_id) = self.load_or_open_document(draft_id, read_only) else {
            self.set_notice(format!("原稿の読込失敗: {}", draft_id));
            return false;
        };
        self.assign_document_to_pane(pane_id, document_id);
        self.close_unreferenced_documents();
        if pane_id == self.workspace.active_pane {
            self.viewport_mut().reset_to_cursor();
        }
        self.update_last_draft_config();
        true
    }

    /// Commits any IME composition into the active document (discarding it
    /// for read-only documents). Returns true when text was inserted.
    pub(super) fn commit_ime_into_active_document(&mut self) -> bool {
        let flushed = self.ime.flush_and_commit_all();
        // Committing clauses records selections in the learning store.
        self.sync_learning_dirty();
        if flushed.is_empty() {
            return false;
        }
        if self.active_document().read_only {
            self.set_notice(READ_ONLY_NOTICE);
            return false;
        }
        self.doc_buffer_mut().insert(&flushed);
        self.mark_doc_dirty();
        self.viewport_mut().reset_to_cursor();
        true
    }

    /// Read-only guard shared by keyboard edit routes: when the active
    /// document is read-only, shows the read-only notice and returns the
    /// refresh mode for the rejection (`ForceFull` when a menu was just
    /// closed, otherwise `QualityGc16`). Returns `None` when writable.
    pub(super) fn reject_if_read_only(&mut self, was_menu_open: bool) -> Option<RefreshMode> {
        if !self.active_document().read_only {
            return None;
        }
        self.set_notice(READ_ONLY_NOTICE);
        Some(if was_menu_open {
            RefreshMode::ForceFull
        } else {
            RefreshMode::QualityGc16
        })
    }

    /// Phase 4A focus switch: commits IME composition, clears the phantom
    /// gap, saves the leaving pane's cursor/selection, then restores the
    /// entering pane's (translated through any intervening edits).
    pub fn switch_active_pane(&mut self, target: PaneId) -> RefreshMode {
        if !self.workspace.split_enabled || target == self.workspace.active_pane {
            return RefreshMode::None;
        }
        let _ = self.commit_ime_into_active_document();
        self.clear_phantom_gap();
        self.save_pane_cursor_from_buffer(self.workspace.active_pane);
        self.last_candidate_bar = None;
        self.workspace.active_pane = target;
        self.restore_pane_cursor_to_buffer(target);
        RefreshMode::QualityGc16
    }

    /// Flushes a distinct dirty Secondary document before it can be
    /// dropped/replaced. Returns false (with the save-failure notice
    /// shown) when that document failed to save; true when the Secondary
    /// shares the Primary document, is clean/read-only, or now saved.
    pub(super) fn flush_dirty_secondary_if_distinct(&mut self) -> bool {
        let primary_doc = self.pane(PaneId::Primary).document_id;
        let secondary_doc = self.pane(PaneId::Secondary).document_id;
        if secondary_doc == primary_doc {
            return true;
        }
        let secondary_dirty = self.document(secondary_doc).is_some_and(|doc| {
            !doc.read_only && ((doc.dirty && !doc.is_saved_state()) || doc.has_uncompacted_wal())
        });
        if !secondary_dirty {
            return true;
        }
        let flush = self.flush_and_save_draft_result(false);
        if !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            return false;
        }
        true
    }

    /// Phase 4A Ctrl+E: toggles split screen. Enabling defaults the
    /// secondary pane to the same draft as the primary (same-draft dual
    /// view). Disabling first flushes every dirty document; a distinct
    /// dirty secondary document that fails to save blocks the toggle.
    pub fn toggle_split_screen(&mut self) -> RefreshMode {
        if !self.workspace.split_enabled {
            let _ = self.commit_ime_into_active_document();
            self.clear_phantom_gap();
            self.sync_active_pane_from_buffer();
            // Safety: a distinct dirty document lingering in the hidden
            // secondary pane (should not occur in single mode) must be
            // flushed before it is dropped below.
            let primary_doc = self.pane(PaneId::Primary).document_id;
            if !self.flush_dirty_secondary_if_distinct() {
                return RefreshMode::QualityGc16;
            }
            // Phase 4B mutual exclusion: enabling split closes the
            // outline (the primary document is unchanged).
            self.workspace.outline.open = false;
            self.workspace.outline.focused = false;
            self.workspace.split_enabled = true;
            self.workspace.active_pane = PaneId::Primary;
            // Always open same-draft dual view on the Primary pane's
            // current document (review P0-2): the fresh secondary view
            // starts at the shared buffer cursor with a reset viewport,
            // layout cache and draw stamp (via `reset_to_document`).
            self.assign_document_to_pane(PaneId::Secondary, primary_doc);
            self.close_unreferenced_documents();
            self.set_notice("分割画面 ON");
            RefreshMode::ForceFull
        } else if self.disable_split_screen() {
            // `disable_split_screen` already restored the primary
            // pane, rebound/closed documents and cleared split state.
            self.set_notice("分割画面 OFF");
            RefreshMode::ForceFull
        } else {
            // Distinct dirty secondary failed to save: stay split.
            RefreshMode::QualityGc16
        }
    }

    /// Closes split screen with exactly the Phase 4A Ctrl+E-off safety
    /// protocol (flush first; a distinct dirty secondary document that
    /// fails to save blocks the close and nothing is dropped). Shared
    /// by Ctrl+E and by Phase 4B outline opening. Returns true when
    /// split screen is now disabled.
    pub(super) fn disable_split_screen(&mut self) -> bool {
        if !self.workspace.split_enabled {
            return true;
        }
        let primary_doc = self.pane(PaneId::Primary).document_id;
        let secondary_doc = self.pane(PaneId::Secondary).document_id;
        let distinct_secondary = secondary_doc != primary_doc;
        let flush = self.flush_and_save_draft_result(false);
        if distinct_secondary && !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            return false;
        }
        if flush.manuscript_saved() {
            self.log_auxiliary_flush_failure("ToggleSplitOff", &flush);
        }
        self.clear_phantom_gap();
        self.save_pane_cursor_from_buffer(self.workspace.active_pane);
        self.workspace.active_pane = PaneId::Primary;
        self.restore_pane_cursor_to_buffer(PaneId::Primary);
        self.workspace.split_enabled = false;
        self.clear_split_diff_state();
        if distinct_secondary {
            self.assign_document_to_pane(PaneId::Secondary, primary_doc);
        }
        self.close_unreferenced_documents();
        true
    }

    pub fn has_active_pairing_prompt(&self) -> bool {
        self.bt.active_pairing_prompt().is_some()
    }

    pub fn exit_save_failure_confirmed(&self) -> bool {
        self.exit_save_failure_confirmed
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
        Instant::now() + self.sim_time_offset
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
            self.exit_save_failure_confirmed = false;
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

    pub(super) fn create_and_switch_new_draft(&mut self) -> bool {
        self.clear_phantom_gap();
        let Some(flush) = self.flush_before_transition("CreateNewDraft") else {
            return false;
        };
        match self.drafts.create_new_draft() {
            Ok(rec) => {
                let new_id = rec.summary.id.clone();
                let document_id =
                    self.create_document_state(new_id.clone(), String::new(), false, false, None);
                let active = self.workspace.active_pane;
                self.assign_document_to_pane(active, document_id);
                self.close_unreferenced_documents();
                self.update_last_draft_config();
                let notice = match flush.auxiliary_failure_label() {
                    Some(aux_label) => format!("新規原稿: {}（{}）", new_id, aux_label),
                    None => format!("新規原稿: {}", new_id),
                };
                self.set_notice(notice);
                true
            }
            Err(err) => {
                eprintln!("[draft] Failed to create new draft: {}", err);
                let msg = format!("新規原稿の作成失敗: {}", err);
                self.active_document_mut().save_error_notice = Some(msg.clone());
                self.set_notice(msg);
                false
            }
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
        let pane = self.active_pane_mut();
        match pane.phantom_gap.as_mut() {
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
                pane.phantom_gap = Some(PhantomDeletionGap {
                    anchor_byte,
                    hidden_text: deleted.to_string(),
                    cursor_at_gap_end: forward,
                });
            }
        }
        let deadline = self.now() + DELETE_REFLOW_DELAY;
        self.active_pane_mut().phantom_deadline = Some(deadline);
    }

    pub(super) fn clear_phantom_gap(&mut self) {
        self.active_pane_mut().clear_phantom();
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
