mod diff_mode;
mod display;
mod keyboard;
mod menu;
mod outline;
mod timers;
mod workspace;

use crate::bluetooth::{BluetoothService, BtCommand};
use crate::config::{AppConfig, WriterFontFamily};
use crate::hardware::DeviceState;
use crate::ime::JapaneseImeController;
use crate::input::KeyboardLifecycle;
use crate::render::{GrayCanvas, SwashFontEngine};
use crate::ui::{CandidateBarLayout, MenuTab, SplitGeometry, WriterViewport};
use crate::writer::save_worker::{BackgroundSaveWorker, DraftWriteOutcome, SaveJobDone};
use crate::writer::wal::{WAL_DATA_OFFSET, WAL_MIN_FILE_BYTES};
use crate::writer::{
    translate_position_through_edit, DraftRepository, PaneLayoutCache, ParagraphTree,
    PhantomDeletionGap, RecoveryCandidate, RecoveryKind, WalReconcileEvent, WriterDocumentBuffer,
};

pub use workspace::{
    DiffCache, DocumentId, DocumentState, OutlineState, PaneDrawStamp, PaneId, PaneState,
};

/// Short status-bar notice shown when an edit is blocked on a read-only
/// document (Phase 4A).
pub(super) const READ_ONLY_NOTICE: &str = "読み取り専用のため編集できません";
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
    let Some(dirty_since) = doc.dirty_since else {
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
        && doc.last_persisted_snapshot.is_some()
        && doc.base_disk_fingerprint.is_some()
    {
        return true;
    }
    if now.duration_since(dirty_since) >= WriterApp::autosave_ceiling_for_bytes(byte_len) {
        return true;
    }
    byte_len > 256 * 1024
        && doc
            .last_edit_at
            .is_some_and(|last_edit| now.duration_since(last_edit) >= Duration::from_secs(10))
}

pub struct WriterApp {
    pub config: AppConfig,
    pub config_path: PathBuf,
    pub ime: JapaneseImeController,
    pub drafts: DraftRepository,
    /// Phase 4A: open documents (at most one per pane in practice; both
    /// panes may reference the same entry for same-draft dual view).
    pub documents: Vec<DocumentState>,
    /// Phase 4A: [Primary, Secondary] window states.
    pub panes: [PaneState; 2],
    pub active_pane: PaneId,
    pub split_enabled: bool,
    /// Phase 4B outline-mode state (mutually exclusive with split).
    pub outline: OutlineState,
    /// Phase 4C split-diff mode (only meaningful while split is enabled
    /// with distinct primary/secondary documents; Secondary = left
    /// baseline, Primary = right current manuscript).
    pub split_diff_enabled: bool,
    pub diff_cache: DiffCache,
    /// Hunk index diff navigation last jumped to (reset on any cache
    /// rebuild, so repeated Alt+PageUp/Down walks the diff list).
    pub diff_current_hunk: Option<usize>,
    /// Phase 4C `[ 原稿 ]` menu flag: when on, tapping a draft row opens
    /// it in the Secondary pane instead of the active pane.
    pub menu_open_draft_in_secondary: bool,
    next_document_id: DocumentId,
    last_background_save_doc: Option<DocumentId>,
    pub config_dirty: bool,
    config_dirty_since: Option<Instant>,
    last_saved_config: AppConfig,
    async_autosave: bool,
    save_worker: Option<BackgroundSaveWorker>,
    /// A Draft-tab visit deferred its index refresh because a
    /// background save was in flight; honored on save completion.
    pub(super) draft_index_refresh_pending: bool,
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
    pub(super) last_rendered_pairing_prompt_id: Option<u64>,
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
    // Split-render incremental tracking (Phase 4A): the inactive pane's
    // pixels are preserved across frames only when geometry, font key,
    // config epoch, overlay state and the inactive document are unchanged.
    /// Frozen `(user-store learning instant, offset-adjusted instant)` so
    /// virtual-time advances preserve the original shared-flush semantics.
    learning_dirty_cache: Option<(Instant, Instant)>,
    pub(super) split_config_epoch: u64,
    pub(super) split_last_geometry: Option<SplitGeometry>,
    pub(super) split_last_font_key: Option<(u16, WriterFontFamily, i8)>,
    pub(super) split_last_config_epoch: u64,
    pub(super) split_overlay_was_active: bool,
    /// Reused scratch canvas for split-pane rendering (review P0-3: the
    /// per-keystroke ~1.5 MB allocation is gone).
    pub(super) split_scratch_canvas: GrayCanvas,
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
        let wal_notice: Option<String> = if wal_events
            .iter()
            .any(|event| matches!(event, WalReconcileEvent::QuarantinedConflict { .. }))
        {
            Some("外部編集を検出したため差分ログを退避しました".to_string())
        } else if wal_events
            .iter()
            .any(|event| matches!(event, WalReconcileEvent::QuarantinedCorrupt { .. }))
        {
            Some("差分ログ破損のため退避しました".to_string())
        } else if wal_events.iter().any(|event| {
            matches!(
                event,
                WalReconcileEvent::Recovered { .. } | WalReconcileEvent::RecoveredFromBackup { .. }
            )
        }) {
            Some("前回終了時の自動保存を復元しました".to_string())
        } else {
            None
        };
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
            config_path,
            ime,
            drafts,
            documents,
            panes: [primary_pane, secondary_pane],
            active_pane: PaneId::Primary,
            split_enabled: false,
            outline: OutlineState::new(),
            split_diff_enabled: false,
            diff_cache: DiffCache::new(),
            diff_current_hunk: None,
            menu_open_draft_in_secondary: false,
            next_document_id: 2,
            last_background_save_doc: None,
            config_dirty: false,
            config_dirty_since: None,
            last_saved_config,
            async_autosave: false,
            save_worker: None,
            draft_index_refresh_pending: false,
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
            last_rendered_pairing_prompt_id: None,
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
            learning_dirty_cache: None,
            split_config_epoch: 0,
            split_last_geometry: None,
            split_last_font_key: None,
            split_last_config_epoch: 0,
            split_overlay_was_active: false,
            split_scratch_canvas: GrayCanvas::new(0, 0),
        }
    }

    // ---- Phase 4A workspace accessors (active pane/document views) ----

    pub fn pane(&self, pane_id: PaneId) -> &PaneState {
        &self.panes[pane_id.index()]
    }

    pub fn pane_mut(&mut self, pane_id: PaneId) -> &mut PaneState {
        &mut self.panes[pane_id.index()]
    }

    pub fn active_pane(&self) -> &PaneState {
        self.pane(self.active_pane)
    }

    pub fn active_pane_mut(&mut self) -> &mut PaneState {
        let id = self.active_pane;
        self.pane_mut(id)
    }

    pub fn active_pane_id(&self) -> PaneId {
        self.active_pane
    }

    pub fn is_split_enabled(&self) -> bool {
        self.split_enabled
    }

    /// Phase 4B: whether the outline panel is open.
    pub fn outline_open(&self) -> bool {
        self.outline.open
    }

    /// Phase 4B: whether keyboard focus is in the outline list.
    pub fn outline_focused(&self) -> bool {
        self.outline.open && self.outline.focused
    }

    /// Phase 4B: cached outline entries of the primary document.
    pub fn outline_entries(&self) -> &[crate::writer::OutlineEntry] {
        &self.outline.entries
    }

    /// Phase 4B: absolute index of the selected outline entry.
    pub fn outline_selected_index(&self) -> usize {
        self.outline.selected
    }

    /// Phase 4B: absolute entry index at the top of the shown page.
    pub fn outline_page_start(&self) -> usize {
        self.outline.page_start
    }

    fn document_index(&self, document_id: DocumentId) -> Option<usize> {
        self.documents.iter().position(|d| d.id == document_id)
    }

    pub fn document(&self, document_id: DocumentId) -> Option<&DocumentState> {
        self.documents.iter().find(|d| d.id == document_id)
    }

    pub fn document_mut(&mut self, document_id: DocumentId) -> Option<&mut DocumentState> {
        self.documents.iter_mut().find(|d| d.id == document_id)
    }

    pub fn document_by_draft_id(&self, draft_id: &str) -> Option<&DocumentState> {
        self.documents.iter().find(|d| d.draft_id == draft_id)
    }

    pub fn active_document_id(&self) -> DocumentId {
        self.active_pane().document_id
    }

    pub fn active_document(&self) -> &DocumentState {
        let id = self.active_document_id();
        self.document(id)
            .expect("active pane document must be open")
    }

    pub fn active_document_mut(&mut self) -> &mut DocumentState {
        let id = self.active_document_id();
        self.document_mut(id)
            .expect("active pane document must be open")
    }

    pub fn primary_document(&self) -> &DocumentState {
        let id = self.pane(PaneId::Primary).document_id;
        self.document(id)
            .expect("primary pane document must be open")
    }

    /// Buffer of the active pane's document. For same-draft dual panes the
    /// buffer cursor/selection mirror the active pane.
    pub fn doc_buffer(&self) -> &WriterDocumentBuffer {
        &self.active_document().buffer
    }

    pub fn doc_buffer_mut(&mut self) -> &mut WriterDocumentBuffer {
        &mut self.active_document_mut().buffer
    }

    pub fn current_draft_id(&self) -> &str {
        &self.active_document().draft_id
    }

    pub fn doc_dirty(&self) -> bool {
        self.active_document().dirty
    }

    pub fn set_active_doc_dirty(&mut self, dirty: bool) {
        let document_id = self.active_document_id();
        self.set_document_dirty(document_id, dirty);
    }

    pub(super) fn set_document_dirty(&mut self, document_id: DocumentId, dirty: bool) {
        let now = self.now();
        if let Some(doc) = self.document_mut(document_id) {
            doc.dirty = dirty;
            if dirty {
                // `last_edit_at` tracks the most recent edit (large-file
                // idle autosave), while `dirty_since` keeps the start of
                // the quiet period and is only set once.
                doc.last_edit_at = Some(now);
                if doc.dirty_since.is_none() {
                    doc.dirty_since = Some(now);
                }
            } else {
                doc.dirty_since = None;
                doc.last_edit_at = None;
            }
        }
    }

    pub fn viewport(&self) -> &WriterViewport {
        &self.active_pane().viewport
    }

    pub fn viewport_mut(&mut self) -> &mut WriterViewport {
        &mut self.active_pane_mut().viewport
    }

    pub fn layout_cache(&self) -> &PaneLayoutCache {
        &self.active_pane().layout_cache
    }

    pub fn layout_cache_mut(&mut self) -> &mut PaneLayoutCache {
        &mut self.active_pane_mut().layout_cache
    }

    pub fn phantom_gap(&self) -> Option<&PhantomDeletionGap> {
        self.active_pane().phantom_gap.as_ref()
    }

    pub fn active_document_read_only(&self) -> bool {
        self.active_document().read_only
    }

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

    pub fn any_document_dirty(&self) -> bool {
        self.documents.iter().any(|d| d.dirty && !d.read_only)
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
        for doc in &self.documents {
            if doc.dirty && !doc.read_only {
                consider(doc.dirty_since);
            }
        }
        if self.config_dirty {
            consider(self.config_dirty_since);
        }
        consider(self.learning_dirty_since_adjusted());
        earliest
    }

    /// Learning dirty-since in `now()` coordinates (virtual-time frozen
    /// cache aware), shared by `effective_dirty_since` and the timer's
    /// learning-due check so `advance_virtual_time` semantics agree.
    pub(super) fn learning_dirty_since_adjusted(&self) -> Option<Instant> {
        let learning_since = self.ime.kkc_engine.user_store.learning_dirty_since()?;
        Some(match self.learning_dirty_cache {
            Some((source, adjusted)) if source == learning_since => adjusted,
            _ => learning_since + self.sim_time_offset,
        })
    }

    fn allocate_document_id(&mut self) -> DocumentId {
        let id = self.next_document_id;
        self.next_document_id = self.next_document_id.wrapping_add(1).max(1);
        id
    }

    /// Creates and registers a fresh `DocumentState`. Mirrors the initial
    /// document construction in `new`: clean documents start at their
    /// persisted save point.
    pub(super) fn create_document_state(
        &mut self,
        draft_id: String,
        content: String,
        dirty: bool,
        read_only: bool,
        save_error_notice: Option<String>,
    ) -> DocumentId {
        self.create_document_state_from_tree(
            draft_id,
            ParagraphTree::from_str(&content),
            dirty,
            read_only,
            save_error_notice,
        )
    }

    /// [`Self::create_document_state`] for an already-streamed tree:
    /// no full-text `String` is materialized on the way in.
    pub(super) fn create_document_state_from_tree(
        &mut self,
        draft_id: String,
        tree: ParagraphTree,
        dirty: bool,
        read_only: bool,
        save_error_notice: Option<String>,
    ) -> DocumentId {
        let id = self.allocate_document_id();
        let mut buffer = WriterDocumentBuffer::from_tree(tree);
        buffer.mark_save_point();
        let dirty_since = dirty.then(|| self.now());
        self.documents.push(DocumentState::new(
            id,
            draft_id,
            buffer,
            dirty,
            read_only,
            save_error_notice,
            dirty_since,
        ));
        id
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

    pub(super) fn assign_document_to_pane(&mut self, pane_id: PaneId, document_id: DocumentId) {
        let idx = match self.document_index(document_id) {
            Some(idx) => idx,
            None => return,
        };
        let buffer = &self.documents[idx].buffer;
        self.panes[pane_id.index()].reset_to_document(document_id, buffer);
        // Phase 4C invariant: split-diff requires split mode with two
        // distinct documents. Any reassignment that breaks that (same
        // document in both panes, or split off) turns diff mode off.
        let distinct = self.panes[0].document_id != self.panes[1].document_id;
        if !self.split_enabled || !distinct {
            self.clear_split_diff_state();
        }
    }

    /// Removes documents no pane references (post-flush cleanup after a
    /// pane switched documents or split mode was turned off). In single
    /// mode only the active pane's document survives: the hidden
    /// Secondary pane is rebound to it so it can never pin (or later
    /// resurrect) the boot draft after a switch/new/recovery (review P0-2).
    pub(super) fn close_unreferenced_documents(&mut self) {
        if !self.split_enabled {
            let active_id = self.active_document_id();
            if self.pane(PaneId::Secondary).document_id != active_id {
                if let Some(idx) = self.document_index(active_id) {
                    let buffer = &self.documents[idx].buffer;
                    self.panes[PaneId::Secondary.index()].reset_to_document(active_id, buffer);
                } else {
                    self.panes[PaneId::Secondary.index()].document_id = active_id;
                }
            }
            self.documents.retain(|d| d.id == active_id);
            return;
        }
        let referenced: Vec<DocumentId> = self.panes.iter().map(|p| p.document_id).collect();
        self.documents.retain(|d| referenced.contains(&d.id));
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
        if pane_id == self.active_pane {
            self.viewport_mut().reset_to_cursor();
        }
        self.update_last_draft_config();
        true
    }

    /// Saves the pane's cursor/selection from its document buffer. For the
    /// active pane this is the authoritative direction (buffer -> pane);
    /// `seen_*` is advanced to the buffer's current version.
    pub(super) fn save_pane_cursor_from_buffer(&mut self, pane_id: PaneId) {
        let doc_id = self.pane(pane_id).document_id;
        let Some(doc_idx) = self.document_index(doc_id) else {
            return;
        };
        let (cursor, anchor, generation, version) = {
            let buffer = &self.documents[doc_idx].buffer;
            (
                buffer.cursor(),
                buffer.selection_anchor(),
                buffer.doc_generation(),
                buffer.edit_version(),
            )
        };
        let pane = self.pane_mut(pane_id);
        pane.cursor = cursor;
        pane.selection_anchor = anchor;
        pane.seen_generation = generation;
        pane.seen_edit_version = version;
    }

    pub(super) fn sync_active_pane_from_buffer(&mut self) {
        let id = self.active_pane;
        self.save_pane_cursor_from_buffer(id);
    }

    /// Translates a pane's saved cursor/selection through edits made to its
    /// document since the pane was last synchronized (the other pane's
    /// edits in same-draft dual view). Falls back to clamp+snap when the
    /// edit history window has moved past the pane or the document was
    /// wholesale replaced (generation change).
    pub(super) fn sync_pane_with_document(&mut self, pane_id: PaneId) {
        let doc_id = self.pane(pane_id).document_id;
        let Some(doc_idx) = self.document_index(doc_id) else {
            return;
        };
        let (mut cursor, mut anchor, seen_generation, seen_version) = {
            let pane = self.pane(pane_id);
            (
                pane.cursor,
                pane.selection_anchor,
                pane.seen_generation,
                pane.seen_edit_version,
            )
        };
        let (generation, version, len) = {
            let buffer = &self.documents[doc_idx].buffer;
            (
                buffer.doc_generation(),
                buffer.edit_version(),
                buffer.byte_len(),
            )
        };
        if seen_generation != generation {
            if doc_id != self.active_document_id() {
                // A different document than the active one was wholesale
                // replaced while inactive: its buffer cursor is the only
                // sensible starting point.
                cursor = self.documents[doc_idx].buffer.cursor();
                anchor = self.documents[doc_idx].buffer.selection_anchor();
            } else {
                cursor = self.documents[doc_idx]
                    .buffer
                    .snap_position_to_cluster_boundary(cursor.min(len));
                anchor = anchor.map(|a| {
                    self.documents[doc_idx]
                        .buffer
                        .snap_position_to_cluster_boundary(a.min(len))
                });
            }
        } else if seen_version != version {
            match self.documents[doc_idx]
                .buffer
                .merged_edit_since(seen_version)
            {
                Ok(Some(edit)) => {
                    cursor = self.documents[doc_idx]
                        .buffer
                        .snap_position_to_cluster_boundary(translate_position_through_edit(
                            cursor, edit,
                        ));
                    anchor = anchor.map(|a| {
                        self.documents[doc_idx]
                            .buffer
                            .snap_position_to_cluster_boundary(translate_position_through_edit(
                                a, edit,
                            ))
                    });
                }
                Ok(None) => {}
                Err(()) => {
                    cursor = self.documents[doc_idx]
                        .buffer
                        .snap_position_to_cluster_boundary(cursor.min(len));
                    anchor = anchor.map(|a| {
                        self.documents[doc_idx]
                            .buffer
                            .snap_position_to_cluster_boundary(a.min(len))
                    });
                }
            }
        }
        if anchor == Some(cursor) {
            anchor = None;
        }
        let pane = self.pane_mut(pane_id);
        pane.cursor = cursor;
        pane.selection_anchor = anchor;
        pane.seen_generation = generation;
        pane.seen_edit_version = version;
    }

    pub(super) fn sync_inactive_pane_with_document(&mut self) {
        let other = self.active_pane.other();
        self.sync_pane_with_document(other);
    }

    /// Restores a pane's saved cursor/selection into its document buffer:
    /// clears the pane phantom, translates the saved position through any
    /// intervening edits, then writes it back as the buffer cursor.
    pub(super) fn restore_pane_cursor_to_buffer(&mut self, pane_id: PaneId) {
        self.pane_mut(pane_id).clear_phantom();
        self.sync_pane_with_document(pane_id);
        let (cursor, anchor) = {
            let pane = self.pane(pane_id);
            (pane.cursor, pane.selection_anchor)
        };
        let doc_id = self.pane(pane_id).document_id;
        if let Some(doc_idx) = self.document_index(doc_id) {
            self.documents[doc_idx]
                .buffer
                .set_cursor_and_selection(cursor, anchor);
        }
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
        if !self.split_enabled || target == self.active_pane {
            return RefreshMode::None;
        }
        let _ = self.commit_ime_into_active_document();
        self.clear_phantom_gap();
        self.save_pane_cursor_from_buffer(self.active_pane);
        self.last_candidate_bar = None;
        self.active_pane = target;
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
        if !self.split_enabled {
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
            self.outline.open = false;
            self.outline.focused = false;
            self.split_enabled = true;
            self.active_pane = PaneId::Primary;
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
        if !self.split_enabled {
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
        self.save_pane_cursor_from_buffer(self.active_pane);
        self.active_pane = PaneId::Primary;
        self.restore_pane_cursor_to_buffer(PaneId::Primary);
        self.split_enabled = false;
        self.clear_split_diff_state();
        if distinct_secondary {
            self.assign_document_to_pane(PaneId::Secondary, primary_doc);
        }
        self.close_unreferenced_documents();
        true
    }

    pub(super) fn autosave_ceiling_for_bytes(byte_len: usize) -> Duration {
        crate::app::autosave_ceiling_for_bytes(byte_len)
    }

    pub(super) fn is_doc_autosave_due(doc: &DocumentState, now: Instant) -> bool {
        crate::app::is_doc_autosave_due(doc, now)
    }

    /// Next dirty, writable, non-saved document for the background worker,
    /// rotating after the last submitted document.
    pub(super) fn next_background_save_document(&self) -> Option<DocumentId> {
        if self.documents.is_empty() {
            return None;
        }
        let start = self
            .last_background_save_doc
            .and_then(|id| self.documents.iter().position(|d| d.id == id))
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let now = self.now();
        for offset in 0..self.documents.len() {
            let doc = &self.documents[(start + offset) % self.documents.len()];
            if doc.dirty
                && !doc.read_only
                && !doc.is_saved_state()
                && Self::is_doc_autosave_due(doc, now)
            {
                return Some(doc.id);
            }
        }
        None
    }

    pub fn invalidate_display_state(&mut self) {
        self.needs_full_refresh = true;
        self.pending_retry_mode = RefreshMode::None;
        self.display_retry_at = None;
        self.display_retry_attempts = 0;
        // Any preserved split pixels are void after sleep/wake-style
        // invalidation; force both panes to redraw on the next frame.
        self.invalidate_split_cache();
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
        self.effective_dirty_since().is_some()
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
        if self.config_dirty_since.is_none() {
            self.config_dirty_since = Some(self.now());
        }
    }

    pub fn mark_doc_dirty(&mut self) {
        let id = self.active_document_id();
        self.set_document_dirty(id, true);
    }

    pub(super) fn update_config(&mut self, update: impl FnOnce(&mut AppConfig)) {
        let before = self.config.clone();
        update(&mut self.config);
        if self.config != before {
            self.split_config_epoch = self.split_config_epoch.wrapping_add(1);
        }
        if self.config != self.last_saved_config {
            self.mark_config_dirty();
        } else {
            self.config_dirty = false;
            self.config_dirty_since = None;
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
        self.documents
            .iter()
            .find_map(|doc| doc.save_error_notice.as_deref())
    }

    /// Clears the exit-save-failure latch only once no open document
    /// carries a save error any more (review P1-6).
    pub(super) fn clear_exit_save_failure_if_no_errors(&mut self) {
        if self
            .documents
            .iter()
            .all(|doc| doc.save_error_notice.is_none())
        {
            self.exit_save_failure_confirmed = false;
        }
    }

    pub fn native_size(&self) -> (usize, usize) {
        (self.native_w, self.native_h)
    }

    /// Freezes the user-store learning instant into sim-time coordinates
    /// the first time it is observed dirty (called from
    /// `advance_virtual_time` before the offset moves, preserving the
    /// original shared dirty-since semantics under virtual time).
    fn sync_learning_dirty(&mut self) {
        match self.ime.kkc_engine.user_store.learning_dirty_since() {
            None => self.learning_dirty_cache = None,
            Some(source) => {
                let stale = self
                    .learning_dirty_cache
                    .is_none_or(|(cached_source, _)| cached_source != source);
                if stale {
                    self.learning_dirty_cache = Some((source, source + self.sim_time_offset));
                }
            }
        }
    }

    fn clear_dirty_since_if_clean(&mut self) {
        if !self.any_document_dirty()
            && !self.config_dirty
            && !self.ime.kkc_engine.user_store.is_learning_dirty()
        {
            self.config_dirty_since = None;
            self.flush_retry_after = None;
            for doc in &mut self.documents {
                if !doc.dirty {
                    doc.dirty_since = None;
                    doc.last_edit_at = None;
                }
            }
        }
    }

    pub fn save_config(&mut self) -> bool {
        if !self.config_dirty {
            return true;
        }
        match self.config.save_file(&self.config_path) {
            Ok(()) => {
                self.config_dirty = false;
                self.config_dirty_since = None;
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

    /// O(1) "current content == last persisted content" check (active doc).
    pub fn is_saved_state(&self) -> bool {
        self.active_document().is_saved_state()
    }

    /// Records the active document's current state as its save point.
    pub fn sync_last_saved_state(&mut self) {
        self.active_document_mut().sync_last_saved_state();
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
        let prev_dirty = self.any_document_dirty();
        let prev_error: Vec<Option<String>> = self
            .documents
            .iter()
            .map(|d| d.save_error_notice.clone())
            .collect();
        let now = self.now();
        let mut any_failed = false;

        if let Some(draft_done) = done.draft {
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
                                doc.last_saved_state =
                                    (draft_done.doc_generation, draft_done.content_state_id);
                                match &write_outcome {
                                    DraftWriteOutcome::Compacted { slab_state, .. } => {
                                        if state_matches {
                                            match slab_state {
                                                Some((next_epoch, slab_capacity)) => {
                                                    doc.mark_compacted_in_place_slab(
                                                        draft_done.snapshot.clone(),
                                                        *next_epoch,
                                                        *slab_capacity,
                                                    );
                                                }
                                                None => {
                                                    doc.mark_compacted(draft_done.snapshot.clone());
                                                }
                                            }
                                        } else {
                                            // Typed-during-flight: the disk now holds
                                            // the done snapshot, but the buffer has
                                            // moved on — update WAL/base state from
                                            // the done snapshot without syncing the
                                            // buffer save point to the newer state.
                                            doc.base_disk_fingerprint = Some((
                                                u64::try_from(draft_done.snapshot.byte_len())
                                                    .unwrap_or(u64::MAX),
                                                draft_done.snapshot.doc_hash(),
                                            ));
                                            doc.last_persisted_snapshot =
                                                Some(draft_done.snapshot.clone());
                                            match slab_state {
                                                Some((next_epoch, slab_capacity)) => {
                                                    doc.wal_epoch = *next_epoch;
                                                    doc.wal_slab_capacity = *slab_capacity;
                                                }
                                                None => {
                                                    doc.wal_epoch = 0;
                                                    doc.wal_slab_capacity = 0;
                                                }
                                            }
                                            doc.wal_lsn = 0;
                                            doc.wal_write_offset = WAL_DATA_OFFSET;
                                        }
                                    }
                                    DraftWriteOutcome::WalAppended {
                                        wal_epoch,
                                        new_lsn,
                                        new_write_offset,
                                        slab_capacity,
                                    } => {
                                        doc.last_persisted_snapshot =
                                            Some(draft_done.snapshot.clone());
                                        doc.wal_epoch = *wal_epoch;
                                        doc.wal_lsn = *new_lsn;
                                        doc.wal_write_offset = *new_write_offset;
                                        doc.wal_slab_capacity = *slab_capacity;
                                    }
                                    DraftWriteOutcome::ClearedToBase => {
                                        doc.last_persisted_snapshot =
                                            Some(draft_done.snapshot.clone());
                                        doc.wal_epoch = 0;
                                        doc.wal_lsn = 0;
                                        doc.wal_write_offset = WAL_DATA_OFFSET;
                                        doc.wal_slab_capacity = 0;
                                    }
                                    DraftWriteOutcome::NoChange => {
                                        doc.last_persisted_snapshot =
                                            Some(draft_done.snapshot.clone());
                                    }
                                }
                                if state_matches {
                                    doc.buffer.mark_save_point();
                                    doc.buffer.clear_pending_swaps();
                                    doc.dirty = false;
                                    doc.dirty_since = None;
                                    doc.last_edit_at = None;
                                    doc.save_error_notice = None;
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
                                    doc.dirty = true;
                                    doc.dirty_since = Some(now);
                                    doc.last_edit_at = Some(now);
                                }
                            }
                        }
                    }
                    if should_clear_exit_latch {
                        self.clear_exit_save_failure_if_no_errors();
                    }
                }
                Err(err) => {
                    any_failed = true;
                    eprintln!(
                        "[save] Background save failed for {}: {}",
                        draft_done.draft_id, err
                    );
                    let msg = format!("保存失敗(未保存): {}", err);
                    let doc_id = self
                        .documents
                        .iter()
                        .find(|d| d.draft_id == draft_done.draft_id)
                        .map(|d| d.id);
                    if let Some(doc_id) = doc_id {
                        if let Some(doc) = self.document_mut(doc_id) {
                            doc.dirty = true;
                            doc.save_error_notice = Some(msg.clone());
                        }
                    }
                    self.set_notice(msg);
                }
            }
        }

        if let Some(learning_done) = done.learning {
            match learning_done.result {
                Ok(()) => {
                    self.ime
                        .kkc_engine
                        .user_store
                        .complete_learning_save(learning_done.revision);
                }
                Err(err) => {
                    any_failed = true;
                    eprintln!(
                        "[user_dict] Failed to flush {}: {}",
                        learning_done.path.display(),
                        err
                    );
                }
            }
        }

        if let Some(config_done) = done.config {
            match config_done.result {
                Ok(()) => {
                    self.last_saved_config = config_done.saved_config;
                    if self.config == self.last_saved_config {
                        self.config_dirty = false;
                        self.config_dirty_since = None;
                    } else {
                        // Config changed again while the write was in
                        // flight: stay dirty and restart its quiet period.
                        self.config_dirty = true;
                        self.config_dirty_since = Some(now);
                    }
                }
                Err(err) => {
                    any_failed = true;
                    eprintln!(
                        "[config] Failed to save {}: {}",
                        config_done.path.display(),
                        err
                    );
                }
            }
        }

        if any_failed {
            self.flush_retry_after = Some(now + FLUSH_RETRY_BACKOFF);
        }
        self.sync_learning_dirty();
        self.clear_dirty_since_if_clean();

        let next_error: Vec<Option<String>> = self
            .documents
            .iter()
            .map(|d| d.save_error_notice.clone())
            .collect();
        let mut refresh = if (self.any_document_dirty() != prev_dirty || next_error != prev_error)
            && !self.menu_open
        {
            RefreshMode::QualityGc16
        } else {
            RefreshMode::None
        };

        if self.draft_index_refresh_pending {
            self.draft_index_refresh_pending = false;
            if self.menu_open && self.active_tab == MenuTab::Draft {
                // The in-flight save has landed, so the cached summaries
                // are coherent again: refresh the deferred Draft tab.
                self.drafts.refresh_index();
                refresh = refresh.merge(RefreshMode::QualityGc16);
            }
        }
        refresh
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
        let flush = self.flush_and_save_draft_result(false);
        if !flush.manuscript_saved() {
            self.ensure_manuscript_save_failure_notice(&flush);
            return None;
        }
        self.log_auxiliary_flush_failure(action, &flush);
        Some(flush)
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
            if !flushed.is_empty() && !self.active_document().read_only {
                self.doc_buffer_mut().insert(&flushed);
                self.mark_doc_dirty();
                self.sync_inactive_pane_with_document();
            }
        }
        self.sync_learning_dirty();

        let mut manuscript = PersistenceOutcome::Saved;
        let mut configuration = PersistenceOutcome::Saved;
        let mut ime_learning = PersistenceOutcome::Saved;
        // Phase 4A: flush every writable dirty open document; one
        // document's failure does not stop the others from being saved.
        let document_ids: Vec<DocumentId> = self.documents.iter().map(|d| d.id).collect();
        for document_id in document_ids {
            let Some(doc_idx) = self.document_index(document_id) else {
                continue;
            };
            let (draft_id, dirty, read_only, has_uncompacted_wal, base_fingerprint) = {
                let doc = &self.documents[doc_idx];
                (
                    doc.draft_id.clone(),
                    doc.dirty,
                    doc.read_only,
                    doc.has_uncompacted_wal(),
                    doc.base_disk_fingerprint,
                )
            };
            if read_only || (!dirty && !has_uncompacted_wal) {
                continue;
            }
            let snapshot = self.documents[doc_idx].buffer.snapshot();
            let metrics = self.documents[doc_idx].buffer.text_metrics();
            let current_fingerprint = (
                u64::try_from(snapshot.byte_len()).unwrap_or(u64::MAX),
                snapshot.doc_hash(),
            );
            if base_fingerprint == Some(current_fingerprint) {
                // Content already equals the compacted disk base: any
                // WAL is obsolete and the main file needs no rewrite.
                if has_uncompacted_wal {
                    let _ = self.drafts.remove_wal_file_for(&draft_id);
                }
                let doc = &mut self.documents[doc_idx];
                doc.mark_compacted(snapshot.clone());
                doc.buffer.clear_pending_swaps();
                doc.dirty = false;
                doc.dirty_since = None;
                doc.last_edit_at = None;
                continue;
            }
            if !has_uncompacted_wal && self.documents[doc_idx].is_saved_state() {
                let doc = &mut self.documents[doc_idx];
                doc.dirty = false;
                doc.dirty_since = None;
                doc.last_edit_at = None;
                continue;
            }
            match self.drafts.save_snapshot(&draft_id, &snapshot, metrics) {
                Ok(_) => {
                    let doc = &mut self.documents[doc_idx];
                    doc.mark_compacted(snapshot);
                    doc.buffer.clear_pending_swaps();
                    doc.dirty = false;
                    doc.dirty_since = None;
                    doc.last_edit_at = None;
                    doc.save_error_notice = None;
                    self.clear_exit_save_failure_if_no_errors();
                    eprintln!("[save] Persisted {}", draft_id);
                }
                Err(err) => {
                    eprintln!("[save] Failed to save {}: {}", draft_id, err);
                    let msg = format!("保存失敗(未保存): {}", err);
                    // Best-effort emergency WAL append so the latest
                    // edits survive even though compaction failed. The
                    // manuscript outcome below STILL reports failure,
                    // preserving the abort-suspend-before-save guard.
                    let emergency = {
                        let doc = &self.documents[doc_idx];
                        if doc.dirty
                            && doc.buffer.byte_len() > WAL_MIN_FILE_BYTES
                            && doc.base_disk_fingerprint.is_some()
                        {
                            doc.last_persisted_snapshot.as_ref().map(|prev| {
                                (
                                    prev.clone(),
                                    doc.base_disk_fingerprint.expect("checked above").0,
                                    doc.base_disk_fingerprint.expect("checked above").1,
                                    doc.wal_lsn + 1,
                                    doc.wal_epoch,
                                    doc.wal_write_offset,
                                    doc.wal_slab_capacity,
                                    doc.buffer.pending_swaps_snapshot(),
                                )
                            })
                        } else {
                            None
                        }
                    };
                    if let Some((
                        prev_snapshot,
                        base_len,
                        base_hash,
                        next_lsn,
                        wal_epoch,
                        write_offset,
                        slab_capacity,
                        pending_swaps,
                    )) = emergency
                    {
                        match self.drafts.append_snapshot_to_wal(
                            &draft_id,
                            &prev_snapshot,
                            &snapshot,
                            base_len,
                            base_hash,
                            next_lsn,
                            metrics,
                            wal_epoch,
                            write_offset,
                            slab_capacity,
                            &pending_swaps,
                        ) {
                            Ok(Some((active_epoch, new_write_offset, slab_capacity_used))) => {
                                let doc = &mut self.documents[doc_idx];
                                doc.last_persisted_snapshot = Some(snapshot.clone());
                                doc.wal_epoch = active_epoch;
                                doc.wal_lsn = next_lsn;
                                doc.wal_write_offset = new_write_offset;
                                doc.wal_slab_capacity = slab_capacity_used;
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
                    let doc = &mut self.documents[doc_idx];
                    doc.dirty = true;
                    doc.save_error_notice = Some(msg.clone());
                    self.set_notice(msg.clone());
                    if manuscript == PersistenceOutcome::Saved {
                        manuscript = PersistenceOutcome::Failed(msg);
                    }
                }
            }
        }

        // Documents undone back to their saved content need no disk write.
        for doc in &mut self.documents {
            if doc.is_saved_state() && !doc.read_only {
                doc.dirty = false;
                doc.dirty_since = None;
                doc.last_edit_at = None;
            }
        }
        self.update_last_draft_config();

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
                self.set_notice(format!("保存しました: {}", self.current_draft_id()));
            }
        } else {
            self.flush_retry_after = Some(self.now() + FLUSH_RETRY_BACKOFF);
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
                let active = self.active_pane;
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
        let Some(flush) = self.flush_before_transition("AcceptRecovery") else {
            return false;
        };
        match self.drafts.apply_recovery_tree(&candidate) {
            Ok(rec) => {
                self.pending_recoveries.remove(0);
                // 正式ファイル復旧済みとなった同原稿の BackupForMissingMain 候補は重複させない
                self.pending_recoveries.retain(|c| {
                    !(c.draft_id == candidate.draft_id
                        && c.kind == RecoveryKind::BackupForMissingMain)
                });
                let recovered_id = rec.summary.id.clone();
                // If the recovered draft is already open in the other pane,
                // replace its buffer in place (still one shared instance);
                // otherwise register a fresh document for it.
                let document_id = if let Some(existing_id) =
                    self.document_by_draft_id(&recovered_id).map(|d| d.id)
                {
                    if let Some(doc) = self.document_mut(existing_id) {
                        let recovered_snapshot = rec.tree.snapshot();
                        doc.buffer.set_tree(rec.tree, None);
                        doc.mark_compacted(recovered_snapshot);
                        doc.dirty = false;
                        doc.dirty_since = None;
                        doc.last_edit_at = None;
                        doc.save_error_notice = None;
                    }
                    existing_id
                } else {
                    self.create_document_state_from_tree(
                        recovered_id.clone(),
                        rec.tree,
                        false,
                        false,
                        None,
                    )
                };
                let active = self.active_pane;
                self.assign_document_to_pane(active, document_id);
                // assign resets cursor from buffer (end of recovered text),
                // matching the legacy set_text(None) behaviour.
                self.viewport_mut().reset_to_cursor();
                self.close_unreferenced_documents();
                self.update_last_draft_config();
                let notice = match flush.auxiliary_failure_label() {
                    Some(aux_label) => format!("復旧しました: {}（{}）", recovered_id, aux_label),
                    None => format!("復旧しました: {}", recovered_id),
                };
                self.set_notice(notice);
                true
            }
            Err(err) => {
                eprintln!("[recovery] Failed to apply {}: {}", candidate.draft_id, err);
                let msg = format!("復旧失敗: {}", err);
                self.active_document_mut().save_error_notice = Some(msg.clone());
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
        test_app_with_native(tag, config, 600, 800)
    }

    pub(super) fn test_app_with_native(
        tag: &str,
        config: AppConfig,
        native_w: usize,
        native_h: usize,
    ) -> (WriterApp, TestSandbox) {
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
            native_w,
            native_h,
        );
        (app, sandbox)
    }

    pub(super) fn stop_test_app(mut app: WriterApp, sandbox: TestSandbox) {
        app.bt.shutdown(Duration::from_secs(2));
        drop(app);
        drop(sandbox);
    }

    fn ctrl_stroke(key: crate::ime::KeyCode) -> crate::ime::HardwareKeyStroke {
        crate::ime::HardwareKeyStroke::with_mods(key, false, true, false)
    }

    #[test]
    fn same_draft_dual_panes_keep_independent_cursors_translated_through_edits() {
        use crate::ime::{HardwareKeyStroke, KeyCode};

        let (mut app, root) = test_app("split_same_doc_cursors");
        // NFD kana cluster must survive translation at grapheme boundaries.
        let initial = "あか\u{3099}うえおかきくけこ";
        app.doc_buffer_mut().set_text(initial, None, true);
        app.update_config(|config| config.ime.japanese_mode = false);

        // Ctrl+E opens split in same-draft dual view.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::E)),
            RefreshMode::ForceFull
        );
        assert!(app.split_enabled);
        assert_eq!(app.active_pane, PaneId::Primary);
        assert_eq!(
            app.pane(PaneId::Secondary).document_id,
            app.pane(PaneId::Primary).document_id
        );
        assert_eq!(app.documents.len(), 1);

        // Secondary: cursor after the NFD cluster, selection over "う".
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_pane, PaneId::Secondary);
        let after_nfd = "あか\u{3099}".len();
        let after_u = "あか\u{3099}う".len();
        app.doc_buffer_mut().move_cursor(after_nfd, false);
        app.doc_buffer_mut().move_cursor(after_u, true);
        assert_eq!(
            app.doc_buffer().selection_range(),
            Some((after_nfd, after_u))
        );

        // Back to primary: primary cursor restored at document end.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_pane, PaneId::Primary);
        assert_eq!(app.doc_buffer().cursor(), initial.len());

        // Primary inserts "a" at the head via a real keystroke: the
        // secondary pane's saved cursor/selection shift right by one byte
        // eagerly (wrapper sync), staying on grapheme boundaries.
        app.doc_buffer_mut().move_cursor(0, false);
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().text(), format!("a{initial}"));
        let secondary = app.pane(PaneId::Secondary);
        assert_eq!(
            secondary.cursor,
            after_u + 1,
            "secondary cursor shifted by insert"
        );
        assert_eq!(secondary.selection_anchor, Some(after_nfd + 1));

        // Primary deletes "あ" forward: secondary positions shift back.
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::ForwardDelete)),
            RefreshMode::QualityGc16
        );
        let expected_text = "aか\u{3099}うえおかきくけこ";
        assert_eq!(app.doc_buffer().text(), expected_text);
        let secondary = app.pane(PaneId::Secondary);
        let expected_cursor = "aか\u{3099}う".len();
        let expected_anchor = "aか\u{3099}".len();
        assert_eq!(secondary.cursor, expected_cursor);
        assert_eq!(secondary.selection_anchor, Some(expected_anchor));
        // No non-boundary drift: snap is identity at both positions.
        assert_eq!(
            app.doc_buffer()
                .snap_position_to_cluster_boundary(secondary.cursor),
            secondary.cursor
        );

        // Switching back restores the translated cursor AND selection.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), expected_cursor);
        assert_eq!(
            app.doc_buffer().selection_range(),
            Some((expected_anchor, expected_cursor))
        );

        // Editing in secondary at the head now translates primary's cursor:
        // primary was left at byte 1 (after "a"); insertion at 0 pushes it to 2.
        app.doc_buffer_mut().move_cursor(0, false);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::B));
        assert_eq!(app.pane(PaneId::Primary).cursor, 2);
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), 2);
        assert!(app.doc_buffer().text().starts_with("b"));

        stop_test_app(app, root);
    }

    #[test]
    fn secondary_opening_same_draft_id_shares_one_document_instance() {
        let (mut app, root) = test_app("split_brain_guard");
        let primary_id = app.current_draft_id().to_string();
        let primary_doc = app.active_document_id();
        app.drafts.save_draft("other.txt", "別の原稿").unwrap();

        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        // Re-opening the primary draft in the secondary pane must not load
        // a second buffer for the same draft_id.
        assert!(app.set_pane_document(PaneId::Secondary, &primary_id, false));
        assert_eq!(app.documents.len(), 1);
        assert_eq!(app.pane(PaneId::Secondary).document_id, primary_doc);

        // A distinct draft gets its own document...
        assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));
        assert_eq!(app.documents.len(), 2);
        assert_ne!(app.pane(PaneId::Secondary).document_id, primary_doc);

        // ...and switching back shares (and closes) instead of duplicating.
        assert!(app.set_pane_document(PaneId::Secondary, &primary_id, false));
        assert_eq!(app.documents.len(), 1);
        assert_eq!(app.pane(PaneId::Secondary).document_id, primary_doc);

        // An edit made through the secondary pane is the primary's text.
        assert_eq!(
            app.switch_active_pane(PaneId::Secondary),
            RefreshMode::QualityGc16
        );
        app.doc_buffer_mut().insert("共有確認");
        app.mark_doc_dirty();
        assert_eq!(
            app.switch_active_pane(PaneId::Primary),
            RefreshMode::QualityGc16
        );
        assert!(app.doc_buffer().text().contains("共有確認"));
        assert_eq!(
            app.documents
                .iter()
                .filter(|d| d.draft_id == primary_id)
                .count(),
            1
        );

        stop_test_app(app, root);
    }

    fn open_dual_dirty_app(tag: &str) -> (WriterApp, TestSandbox, String, String) {
        let (mut app, root) = test_app(tag);
        let primary_id = app.current_draft_id().to_string();
        app.drafts.save_draft("other.txt", "other-base").unwrap();
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));
        // Edit both documents (primary first, then secondary, then back).
        app.doc_buffer_mut().insert("P");
        app.mark_doc_dirty();
        assert_eq!(
            app.switch_active_pane(PaneId::Secondary),
            RefreshMode::QualityGc16
        );
        app.doc_buffer_mut().insert("S");
        app.mark_doc_dirty();
        assert_eq!(
            app.switch_active_pane(PaneId::Primary),
            RefreshMode::QualityGc16
        );
        (app, root, primary_id, "other.txt".to_string())
    }

    #[test]
    fn dual_dirty_documents_save_on_ctrl_s_and_background_worker_rotates() {
        use crate::ime::KeyCode;

        let (mut app, root, primary_id, other_id) = open_dual_dirty_app("dual_ctrl_s");
        let primary_path = root.root().join("drafts").join(&primary_id);
        let other_path = root.root().join("drafts").join(&other_id);
        assert!(app.document_by_draft_id(&primary_id).unwrap().dirty);
        assert!(app.document_by_draft_id(&other_id).unwrap().dirty);

        // Ctrl+S flushes ALL dirty open documents.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::S)),
            RefreshMode::QualityGc16
        );
        assert_eq!(fs::read_to_string(&primary_path).unwrap(), "P");
        assert_eq!(fs::read_to_string(&other_path).unwrap(), "other-baseS");
        assert!(!app.document_by_draft_id(&primary_id).unwrap().dirty);
        assert!(!app.document_by_draft_id(&other_id).unwrap().dirty);

        // Background autosave: single in-flight job, then rotation.
        app.enable_async_autosave();
        app.doc_buffer_mut().insert("2");
        app.mark_doc_dirty();
        assert_eq!(
            app.switch_active_pane(PaneId::Secondary),
            RefreshMode::QualityGc16
        );
        app.doc_buffer_mut().insert("2");
        app.mark_doc_dirty();
        let past = Instant::now() - AUTOSAVE_INTERVAL;
        for doc in &mut app.documents {
            doc.dirty_since = Some(past);
        }
        app.tick_timers(); // submits the first dirty document
        app.drain_in_flight_save();
        let primary_saved = fs::read_to_string(&primary_path).unwrap() == "P2";
        let other_saved = fs::read_to_string(&other_path).unwrap() == "other-baseS2";
        assert!(
            primary_saved ^ other_saved,
            "exactly one document per background job (primary={primary_saved}, other={other_saved})"
        );

        app.tick_timers(); // rotates to the remaining dirty document
        app.drain_in_flight_save();
        assert_eq!(fs::read_to_string(&primary_path).unwrap(), "P2");
        assert_eq!(fs::read_to_string(&other_path).unwrap(), "other-baseS2");
        assert!(!app.any_document_dirty());

        stop_test_app(app, root);
    }

    #[test]
    fn dual_dirty_confirm_exit_blocks_on_any_save_failure_then_second_confirm_exits() {
        use crate::hardware::KoboHardware;
        use crate::ui::MenuTouchAction;

        let (mut app, root, primary_id, other_id) = open_dual_dirty_app("dual_confirm_exit");
        let mut hw = KoboHardware::detect();
        let primary_path = root.root().join("drafts").join(&primary_id);
        let other_path = root.root().join("drafts").join(&other_id);
        let blocker = root
            .root()
            .join("drafts")
            .join(format!("{other_id}.tmp.save"));
        fs::create_dir(&blocker).unwrap();

        app.menu_open = true;
        let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert!(!app.exit_requested);
        assert!(app.exit_save_failure_confirmed());
        // The healthy document was still saved; the blocked one stays dirty.
        assert_eq!(fs::read_to_string(&primary_path).unwrap(), "P");
        assert_eq!(fs::read_to_string(&other_path).unwrap(), "other-base");
        let other = app.document_by_draft_id(&other_id).unwrap();
        assert!(other.dirty);
        assert!(other.save_error_notice.is_some());

        fs::remove_dir(&blocker).unwrap();
        app.menu_open = true;
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw),
            RefreshMode::None
        );
        assert!(app.exit_requested);
        assert_eq!(fs::read_to_string(&other_path).unwrap(), "other-baseS");

        stop_test_app(app, root);
    }

    #[test]
    fn single_mode_switch_drops_boot_draft_and_ctrl_e_reopens_current_draft() {
        use crate::hardware::KoboHardware;
        use crate::ime::KeyCode;
        use crate::ui::MenuTouchAction;

        let (mut app, root) = test_app("single_mode_evict_boot");
        let boot_id = app.current_draft_id().to_string();
        app.drafts.save_draft("other.txt", "別原稿").unwrap();
        let mut hw = KoboHardware::detect();

        app.menu_open = true;
        assert_eq!(
            app.apply_menu_action(
                MenuTouchAction::SelectDraft("other.txt".to_string()),
                &mut hw,
            ),
            RefreshMode::ForceFull
        );
        // Review P0-2: the hidden secondary pane must not pin the boot
        // draft in single mode.
        assert_eq!(app.documents.len(), 1, "boot draft must be evicted");
        assert_eq!(app.current_draft_id(), "other.txt");
        assert!(app.document_by_draft_id(&boot_id).is_none());

        // Ctrl+E opens same-draft dual view on the *current* draft.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::E)),
            RefreshMode::ForceFull
        );
        assert!(app.split_enabled);
        assert_eq!(app.documents.len(), 1);
        assert_eq!(
            app.pane(PaneId::Secondary).document_id,
            app.pane(PaneId::Primary).document_id
        );
        assert_eq!(
            app.document(app.pane(PaneId::Secondary).document_id)
                .unwrap()
                .draft_id,
            "other.txt"
        );

        stop_test_app(app, root);
    }

    #[test]
    fn saved_state_dirty_doc_does_not_block_background_rotation() {
        let (mut app, root) = test_app("bg_saved_state_clear");
        app.drafts.save_draft("other.txt", "other-base").unwrap();
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));

        // Primary undone back to its saved content: dirty but saved-state.
        app.doc_buffer_mut().insert("tmp");
        app.mark_doc_dirty();
        assert!(app.doc_buffer_mut().undo());
        app.mark_doc_dirty();
        let primary_doc = app.active_document_id();
        assert!(app.document(primary_doc).unwrap().is_saved_state());
        assert!(app.document(primary_doc).unwrap().dirty);

        // Secondary genuinely modified.
        assert_eq!(
            app.switch_active_pane(PaneId::Secondary),
            RefreshMode::QualityGc16
        );
        app.doc_buffer_mut().insert("S");
        app.mark_doc_dirty();

        app.enable_async_autosave();
        let past = Instant::now() - AUTOSAVE_INTERVAL;
        for doc in &mut app.documents {
            doc.dirty_since = Some(past);
        }
        app.tick_timers();
        assert!(
            app.save_worker_is_busy(),
            "genuinely edited document must go to the background worker"
        );
        app.drain_in_flight_save();
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join("other.txt")).unwrap(),
            "other-baseS"
        );
        assert!(!app.document(primary_doc).unwrap().dirty);

        stop_test_app(app, root);
    }

    #[test]
    fn toggling_split_off_blocks_when_distinct_secondary_save_fails() {
        let (mut app, root, _primary_id, other_id) = open_dual_dirty_app("dual_toggle_block");
        let blocker = root
            .root()
            .join("drafts")
            .join(format!("{other_id}.tmp.save"));
        fs::create_dir(&blocker).unwrap();

        // Active pane is Primary; secondary is distinct+dirty and its save
        // fails, so Ctrl+E must not close the split (no data loss).
        assert_eq!(app.toggle_split_screen(), RefreshMode::QualityGc16);
        assert!(app.split_enabled);

        fs::remove_dir(&blocker).unwrap();
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        assert!(!app.split_enabled);
        assert_eq!(app.active_pane, PaneId::Primary);
        assert_eq!(app.documents.len(), 1);
        assert!(app.document_by_draft_id(&other_id).is_none_or(|d| !d.dirty));

        stop_test_app(app, root);
    }

    #[test]
    fn read_only_pane_blocks_edits_but_allows_navigation_and_copy() {
        use crate::ime::{HardwareKeyStroke, ImePhase, KeyCode};

        let (mut app, root) = test_app("read_only_pane");
        app.drafts
            .save_draft("other.txt", "読専本文です\n第二行です")
            .unwrap();
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));
        let secondary_doc = app.pane(PaneId::Secondary).document_id;
        app.set_document_read_only(secondary_doc, true);
        assert_eq!(
            app.switch_active_pane(PaneId::Secondary),
            RefreshMode::QualityGc16
        );
        assert!(app.active_document().read_only);
        let original = app.doc_buffer().to_string_full();
        app.clipboard = "貼付".to_string();

        // IME romaji start is discarded, no composition lingers.
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
        assert_eq!(app.doc_buffer().to_string_full(), original);
        assert_eq!(app.ime.phase(), ImePhase::Idle);
        assert!(app
            .status_notice()
            .is_some_and(|n| n.contains("読み取り専用")));

        // Enter (IME commit), Backspace and Tab are all blocked.
        for key in [KeyCode::Enter, KeyCode::Backspace, KeyCode::Tab] {
            app.handle_key_stroke(HardwareKeyStroke::simple(key));
            assert_eq!(app.doc_buffer().to_string_full(), original, "{key:?}");
            assert!(app
                .status_notice()
                .is_some_and(|n| n.contains("読み取り専用")));
        }

        // Direct english-mode commit is blocked too.
        app.update_config(|config| config.ime.japanese_mode = false);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::B));
        assert_eq!(app.doc_buffer().to_string_full(), original);

        // Cut / paste / undo / redo are blocked; clipboard untouched.
        for key in [KeyCode::X, KeyCode::V, KeyCode::Z, KeyCode::Y] {
            app.handle_key_stroke(ctrl_stroke(key));
            assert_eq!(app.doc_buffer().to_string_full(), original, "{key:?}");
            assert_eq!(app.clipboard, "貼付");
            assert!(app
                .status_notice()
                .is_some_and(|n| n.contains("読み取り専用")));
        }

        // Cursor movement, paging keys and copy remain available.
        let end = original.len();
        assert_eq!(app.doc_buffer().cursor(), end);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Home));
        assert_eq!(app.doc_buffer().cursor(), "読専本文です\n".len());
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::C)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.clipboard, "第二行です");
        assert_eq!(app.doc_buffer().to_string_full(), original);
        assert!(!app.active_document().dirty);

        // The writable primary pane still edits normally.
        assert_eq!(
            app.switch_active_pane(PaneId::Primary),
            RefreshMode::QualityGc16
        );
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::B));
        assert!(app.doc_buffer().text().contains('b'));
        assert!(app.doc_dirty());

        stop_test_app(app, root);
    }

    #[test]
    fn split_touch_tap_switches_focus_without_paging_and_pages_active_pane() {
        use crate::hardware::KoboHardware;
        use crate::ime::{KeyCode, WritingDirection};

        let (mut app, root) = test_app("split_touch_routing");
        let long_primary = "primary ".repeat(400);
        let long_other = "secondary ".repeat(400);
        app.doc_buffer_mut()
            .set_text(long_primary.clone(), None, true);
        app.drafts.save_draft("other.txt", &long_other).unwrap();
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        assert!(app.set_pane_document(PaneId::Secondary, "other.txt", false));

        // Render once so both pane viewports have real page metrics.
        let fb = crate::display::EinkDisplay::open().unwrap();
        app.render_and_flush(&fb, RefreshMode::ForceFull);

        let (lw, lh) = app
            .config
            .orientation
            .logical_size(app.native_w, app.native_h);
        let geometry = crate::ui::compute_split_geometry(lw, lh, WritingDirection::VerticalRl);
        let mut hw = KoboHardware::detect();

        // Tap the inactive (secondary, left in vertical-RL) pane centre:
        // focus switches, neither pane pages.
        let secondary_before = (
            app.pane(PaneId::Secondary)
                .viewport
                .last_displayed_start_unit,
            app.pane(PaneId::Secondary).viewport.manual_start_unit,
        );
        let primary_before = (
            app.pane(PaneId::Primary).viewport.last_displayed_start_unit,
            app.pane(PaneId::Primary).viewport.manual_start_unit,
        );
        let (nx, ny) = logical_to_native_tap(
            app.config.orientation,
            app.native_w,
            app.native_h,
            geometry.secondary.center_x(),
            geometry.secondary.center_y(),
        );
        assert_eq!(
            app.handle_touch_tap(nx, ny, &mut hw),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_pane, PaneId::Secondary);
        assert_eq!(
            (
                app.pane(PaneId::Secondary)
                    .viewport
                    .last_displayed_start_unit,
                app.pane(PaneId::Secondary).viewport.manual_start_unit,
            ),
            secondary_before,
            "focus tap must not page the secondary"
        );
        assert_eq!(
            (
                app.pane(PaneId::Primary).viewport.last_displayed_start_unit,
                app.pane(PaneId::Primary).viewport.manual_start_unit,
            ),
            primary_before,
            "focus tap must not page the primary"
        );

        // Tap the active secondary's page-next zone (left 28% in vertical):
        // only the secondary pages.
        let zone_x = geometry.secondary.left + geometry.secondary.width() * 0.1;
        let zone_y = geometry.secondary.center_y();
        let (nx, ny) = logical_to_native_tap(
            app.config.orientation,
            app.native_w,
            app.native_h,
            zone_x,
            zone_y,
        );
        assert_eq!(
            app.handle_touch_tap(nx, ny, &mut hw),
            RefreshMode::QualityGc16
        );
        assert_ne!(
            app.pane(PaneId::Secondary).viewport.manual_start_unit,
            secondary_before.1,
            "active-pane zone tap pages the secondary"
        );
        assert_eq!(
            app.pane(PaneId::Primary).viewport.manual_start_unit,
            primary_before.1,
            "active-pane zone tap leaves the primary alone"
        );
        let _ = KeyCode::A;

        stop_test_app(app, root);
    }

    fn ctrl_g() -> crate::ime::HardwareKeyStroke {
        ctrl_stroke(crate::ime::KeyCode::G)
    }

    fn alt_stroke(key: crate::ime::KeyCode) -> crate::ime::HardwareKeyStroke {
        crate::ime::HardwareKeyStroke::with_mods(key, false, false, true)
    }

    #[test]
    fn ctrl_g_outline_lifecycle_and_focus_rules() {
        use crate::ime::{HardwareKeyStroke, ImePhase, KeyCode};

        let (mut app, root) = test_app("outline_lifecycle");
        let doc = "# 一\n本文一\n# 二\n本文二\n# 三\n本文三";
        app.doc_buffer_mut().set_text(doc, None, true);
        app.update_config(|config| config.ime.japanese_mode = false);

        // Closed -> open + focused, selecting the cursor's chapter (# 三).
        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
        assert!(app.outline_open());
        assert!(app.outline_focused());
        assert_eq!(app.outline_entries().len(), 3);
        assert_eq!(app.outline_selected_index(), 2);

        // Navigation moves only the selection; typing is swallowed.
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Up)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.outline_selected_index(), 1);
        for key in [KeyCode::A, KeyCode::X, KeyCode::Tab, KeyCode::Backspace] {
            assert_eq!(
                app.handle_key_stroke(HardwareKeyStroke::simple(key)),
                RefreshMode::None,
                "outline-focused {key:?} must not leak into the editor"
            );
            assert_eq!(app.doc_buffer().to_string_full(), doc);
            assert_eq!(app.ime.phase(), ImePhase::Idle);
        }

        // Enter jumps the editor cursor to the heading's start_byte
        // and returns focus to the editor (outline stays open).
        let heading_two_at = doc.find("# 二").unwrap();
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
            RefreshMode::QualityGc16
        );
        assert!(app.outline_open());
        assert!(!app.outline_focused());
        assert_eq!(app.doc_buffer().cursor(), heading_two_at);
        assert!(app.viewport().manual_start_unit.is_none());

        // Editor typing works again while the outline stays open
        // (move to the heading line end first so the '#' survives).
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::End)),
            RefreshMode::FastDu
        );
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A)),
            RefreshMode::QualityGc16
        );
        assert!(app.doc_buffer().to_string_full().contains("# 二a"));

        // Ctrl+G from the editor refocuses the outline and re-syncs
        // the selection to the cursor's heading.
        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::QualityGc16);
        assert!(app.outline_focused());
        assert_eq!(app.outline_selected_index(), 1);

        // Escape returns focus to the editor without closing.
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
            RefreshMode::QualityGc16
        );
        assert!(app.outline_open());
        assert!(!app.outline_focused());

        // Ctrl+W toggles Outline <-> Primary editor focus.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
            RefreshMode::QualityGc16
        );
        assert!(app.outline_focused());
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
            RefreshMode::QualityGc16
        );
        assert!(!app.outline_focused());
        assert!(app.outline_open());

        // Ctrl+G from the editor focuses; again from the outline closes.
        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::QualityGc16);
        assert!(app.outline_focused());
        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
        assert!(!app.outline_open());
        assert!(!app.outline_focused());

        stop_test_app(app, root);
    }

    #[test]
    fn outline_enter_jump_uses_start_byte_across_lone_cr() {
        use crate::ime::{HardwareKeyStroke, KeyCode};

        let (mut app, root) = test_app("outline_cr_bridge");
        // Lone '\r' inside a paragraph: ParagraphTree keeps one
        // paragraph (split at '\n' only) while layout caches split
        // further; the jump must bridge via start_byte, not para_idx.
        let doc = "# 一\r本文一は\r本文です\n# 二\n本文二\n# 三\n本文三";
        app.doc_buffer_mut().set_text(doc, None, true);
        // Park the cursor inside the first (CR-laden) paragraph.
        let inside = doc.find("本文一は").unwrap();
        app.doc_buffer_mut().move_cursor(inside, false);

        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
        assert_eq!(app.outline_selected_index(), 0);
        assert_eq!(app.outline_entries().len(), 3);
        assert_eq!(
            app.outline_entries()[1].start_byte,
            doc.find("# 二").unwrap()
        );
        assert_eq!(app.outline_entries()[1].para_idx, 1);

        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Down)),
            RefreshMode::QualityGc16
        );
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Enter)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), doc.find("# 二").unwrap());
        assert_eq!(app.doc_buffer().to_string_full(), doc);
        assert!(!app.outline_focused());

        stop_test_app(app, root);
    }

    #[test]
    fn outline_alt_arrows_move_sections_and_respect_guards() {
        use crate::ime::{HardwareKeyStroke, KeyCode};

        let (mut app, root) = test_app("outline_alt_move");
        let original = "# 第一章\n本文一\n## 1-1\n本文1-1\n## 1-2\n本文1-2\n\
                        # 第二章\n本文二\n# 第三章\n本文三";
        app.doc_buffer_mut().set_text(original, None, true);
        app.update_config(|config| config.ime.japanese_mode = false);

        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
        // Cursor starts in # 第三章; its section moves up twice by
        // Alt+Up with the selection following it (never degenerating
        // into the editor's single-paragraph move).
        assert_eq!(app.outline_selected_index(), 4);
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::Up)),
            RefreshMode::QualityGc16
        );
        assert!(app.doc_buffer().to_string_full().starts_with("# 第一章"));
        assert_eq!(app.outline_selected_index(), 3);
        assert!(app.doc_dirty());
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::Up)),
            RefreshMode::QualityGc16
        );
        let after_two_ups = "# 第三章\n本文三\n# 第一章\n本文一\n## 1-1\n本文1-1\n\
                             ## 1-2\n本文1-2\n# 第二章\n本文二";
        assert_eq!(app.doc_buffer().to_string_full(), after_two_ups);
        assert_eq!(app.outline_selected_index(), 0);
        // Already first: no-op.
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::Up)),
            RefreshMode::None
        );
        assert_eq!(app.doc_buffer().to_string_full(), after_two_ups);
        // Alt+Down swaps back below the first chapter's whole subtree.
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::Down)),
            RefreshMode::QualityGc16
        );
        // # 第三章 now sits below # 第一章's whole subtree (its
        // sub-headings occupy outline indices 1 and 2).
        assert_eq!(app.outline_selected_index(), 3);

        // Draft-focus mode blocks chapter moves.
        app.update_config(|config| config.draft_focus_mode = true);
        let before = app.doc_buffer().to_string_full();
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::Down)),
            RefreshMode::None
        );
        assert_eq!(app.doc_buffer().to_string_full(), before);
        app.update_config(|config| config.draft_focus_mode = false);

        // Read-only blocks with the shared notice.
        app.set_active_document_read_only(true);
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::Down)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().to_string_full(), before);
        assert_eq!(app.status_notice(), Some(READ_ONLY_NOTICE));
        app.set_active_document_read_only(false);

        // One Ctrl+Z in the editor undoes exactly one chapter move.
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Escape)),
            RefreshMode::QualityGc16
        );
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::Z)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().to_string_full(), after_two_ups);

        stop_test_app(app, root);
    }

    #[test]
    fn outline_alt_down_to_trailing_newline_last_chapter_follows_selection() {
        use crate::ime::{HardwareKeyStroke, KeyCode};

        // Regression (Phase 4B review P0): the document ends with
        // '\n', so the last chapter's section includes the terminal
        // empty paragraph; Alt+Down onto it must keep the outline
        // selection on the moved heading.
        let (mut app, root) = test_app("outline_alt_down_last");
        let original = "# 第一章\n本文一\n# 第二章\n本文二\n";
        app.doc_buffer_mut().set_text(original, None, true);

        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
        // Cursor ends in # 第二章; go up to # 第一章, then move it down.
        assert_eq!(app.outline_selected_index(), 1);
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Up)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.outline_selected_index(), 0);
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::Down)),
            RefreshMode::QualityGc16
        );
        assert_eq!(
            app.doc_buffer().to_string_full(),
            "# 第二章\n本文二\n# 第一章\n本文一\n"
        );
        assert_eq!(app.outline_entries()[1].title, "第一章");
        assert_eq!(
            app.outline_selected_index(),
            1,
            "selection must follow the moved # 第一章 heading"
        );
        assert!(app.outline_focused());

        stop_test_app(app, root);
    }

    #[test]
    fn outline_focused_ctrl_o_and_ctrl_l_still_switch_screen() {
        use crate::config::ScreenOrientation;
        use crate::ime::WritingDirection;

        let (mut app, root) = test_app("outline_ctrl_ol");
        app.doc_buffer_mut()
            .set_text("# 一\n本文一\n# 二\n本文二", None, true);
        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
        assert!(app.outline_focused());

        // Ctrl+O rotated while the outline is focused: screen
        // orientation changes and the outline stays open + focused.
        let before_orientation: ScreenOrientation = app.config.orientation;
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(crate::ime::KeyCode::O)),
            RefreshMode::ForceFull
        );
        assert_ne!(app.config.orientation, before_orientation);
        assert!(app.outline_open());
        assert!(app.outline_focused());

        // Ctrl+L toggles writing direction the same way.
        let before_direction = app.config.direction;
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(crate::ime::KeyCode::L)),
            RefreshMode::ForceFull
        );
        assert_ne!(app.config.direction, before_direction);
        assert_eq!(
            app.config.direction,
            match before_direction {
                WritingDirection::VerticalRl => WritingDirection::Horizontal,
                WritingDirection::Horizontal => WritingDirection::VerticalRl,
            }
        );
        assert!(app.outline_open());
        assert!(app.outline_focused());
        // The manuscript is untouched by either shortcut.
        assert_eq!(
            app.doc_buffer().to_string_full(),
            "# 一\n本文一\n# 二\n本文二"
        );

        stop_test_app(app, root);
    }

    #[test]
    fn outline_and_split_are_mutually_exclusive_with_save_guard() {
        use crate::ime::KeyCode;

        let (mut app, root, _primary_id, other_id) = open_dual_dirty_app("outline_mutex");
        let blocker = root
            .root()
            .join("drafts")
            .join(format!("{other_id}.tmp.save"));
        fs::create_dir(&blocker).unwrap();
        // Distinct dirty secondary cannot save: opening the outline
        // must not close the split or drop that document.
        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::QualityGc16);
        assert!(app.split_enabled);
        assert!(!app.outline_open());
        assert!(app.document_by_draft_id(&other_id).is_some_and(|d| d.dirty));

        fs::remove_dir(&blocker).unwrap();
        assert_eq!(app.handle_key_stroke(ctrl_g()), RefreshMode::ForceFull);
        assert!(app.outline_open());
        assert!(!app.split_enabled);
        assert_eq!(app.active_pane, PaneId::Primary);
        assert_eq!(app.documents.len(), 1);

        // Ctrl+E auto-closes the outline with same-draft dual view.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::E)),
            RefreshMode::ForceFull
        );
        assert!(app.split_enabled);
        assert!(!app.outline_open());
        assert!(!app.outline_focused());
        assert_eq!(app.active_pane, PaneId::Primary);
        assert_eq!(
            app.pane(PaneId::Secondary).document_id,
            app.pane(PaneId::Primary).document_id
        );

        stop_test_app(app, root);
    }

    #[test]
    fn ctrl_b_opens_readonly_bak_diff_and_handles_missing_bak() {
        use crate::ime::{HardwareKeyStroke, KeyCode};

        // --- Missing .bak first: notice, no mode change, no error. ---
        let (mut app, root) = test_app("ctrl_b_missing_bak");
        let missing_primary = app.current_draft_id().to_string();
        app.doc_buffer_mut()
            .set_text("基準行\n本文です\n末尾行", Some(0), true);
        assert!(!root
            .root()
            .join("drafts")
            .join(format!("{missing_primary}.bak"))
            .exists());
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
            RefreshMode::QualityGc16
        );
        assert!(!app.split_enabled);
        assert!(!app.is_split_diff_active());
        assert_eq!(app.documents.len(), 1);
        assert_eq!(app.status_notice(), Some("バックアップ(.bak)がありません"));
        assert_eq!(
            app.doc_buffer().to_string_full(),
            "基準行\n本文です\n末尾行"
        );

        // The same holds while the outline is focused (mode preserved).
        assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
        assert!(app.outline_open());
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
            RefreshMode::QualityGc16
        );
        assert!(app.outline_open());
        assert!(!app.split_enabled);

        // Review P1 (menu path): ToggleSplitDiff from the open menu
        // closes the menu with ForceFull even when the backup is
        // missing, so the notice reaches the status bar.
        {
            use crate::hardware::KoboHardware;
            use crate::ui::MenuTouchAction;
            let mut hw = KoboHardware::detect();
            app.menu_open = true;
            app.active_tab = MenuTab::Draft;
            assert_eq!(
                app.apply_menu_action(MenuTouchAction::ToggleSplitDiff, &mut hw),
                RefreshMode::ForceFull
            );
            assert!(!app.menu_open);
            assert_eq!(app.status_notice(), Some("バックアップ(.bak)がありません"));
            assert!(app.outline_open(), "missing .bak keeps the current mode");
            assert!(!app.split_enabled);
        }

        // Once the .bak appears, Ctrl+B from the outline closes it and
        // opens the read-only comparison.
        fs::write(
            root.root()
                .join("drafts")
                .join(format!("{missing_primary}.bak")),
            "基準行\n旧本文です\n末尾行",
        )
        .unwrap();
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
            RefreshMode::ForceFull
        );
        assert!(!app.outline_open());
        assert!(app.is_split_diff_active());
        stop_test_app(app, root);

        // --- Existing .bak: read-only Secondary, never written back. ---
        let (mut app, root) = test_app("ctrl_b_bak_diff");
        let primary_id = app.current_draft_id().to_string();
        let primary_path = root.root().join("drafts").join(&primary_id);
        let bak_path = root.root().join("drafts").join(format!("{primary_id}.bak"));
        let bak_text = "基準行\n旧本文です\n末尾行";
        let primary_text = "基準行\n新本文です\n追加行\n末尾行";
        fs::write(&bak_path, bak_text).unwrap();
        app.doc_buffer_mut().set_text(primary_text, Some(0), true);
        app.set_document_dirty(app.active_document_id(), true);
        app.update_config(|config| config.ime.japanese_mode = false);
        let primary_doc_id = app.active_document_id();

        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
            RefreshMode::ForceFull
        );
        assert!(app.split_enabled);
        assert!(app.is_split_diff_active());
        assert_eq!(app.active_pane, PaneId::Primary);
        let secondary_doc_id = app.pane(PaneId::Secondary).document_id;
        assert_ne!(secondary_doc_id, primary_doc_id);
        let secondary = app.document(secondary_doc_id).unwrap();
        assert_eq!(secondary.draft_id, format!("{primary_id}.bak"));
        assert!(secondary.read_only);
        assert_eq!(secondary.buffer.to_string_full(), bak_text);
        assert_eq!(app.documents.len(), 2);
        // The shared-instance guard: exactly one document per draft_id.
        assert_eq!(
            app.documents
                .iter()
                .filter(|d| d.draft_id == primary_id)
                .count(),
            1
        );

        let hunks = app.split_diff_hunks().to_vec();
        assert_eq!(
            hunks.iter().map(|h| h.kind).collect::<Vec<_>>(),
            vec![
                crate::writer::DiffKind::Equal,
                crate::writer::DiffKind::Modified,
                crate::writer::DiffKind::Equal,
            ]
        );

        // Editing in the read-only Secondary is blocked with the shared
        // notice and leaves its text untouched.
        assert_eq!(
            app.switch_active_pane(PaneId::Secondary),
            RefreshMode::QualityGc16
        );
        let before = app.doc_buffer().to_string_full();
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::B));
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Backspace));
        assert_eq!(app.doc_buffer().to_string_full(), before);
        assert_eq!(app.status_notice(), Some(READ_ONLY_NOTICE));

        // A flush saves the writable Primary but never writes the .bak
        // document back to either file.
        assert_eq!(
            app.switch_active_pane(PaneId::Primary),
            RefreshMode::QualityGc16
        );
        assert!(app.flush_all_dirty(FlushOptions::forced(false)));
        assert_eq!(fs::read_to_string(&primary_path).unwrap(), primary_text);
        assert_eq!(fs::read_to_string(&bak_path).unwrap(), bak_text);

        // Ctrl+B in a distinct-document split just toggles diff mode.
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
            RefreshMode::ForceFull
        );
        assert!(app.split_enabled);
        assert!(!app.is_split_diff_active());
        assert_eq!(
            app.pane(PaneId::Secondary).document_id,
            secondary_doc_id,
            "toggling diff off keeps the comparison document open"
        );
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
            RefreshMode::ForceFull
        );
        assert!(app.is_split_diff_active());

        // Closing split releases the .bak document entirely.
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        assert!(!app.split_enabled);
        assert!(!app.is_split_diff_active());
        assert_eq!(app.documents.len(), 1);
        assert!(app
            .document_by_draft_id(&format!("{primary_id}.bak"))
            .is_none());
        assert_eq!(fs::read_to_string(&bak_path).unwrap(), bak_text);

        stop_test_app(app, root);
    }

    #[test]
    fn split_diff_hunk_navigation_sync_scroll_and_lone_cr_bridge() {
        use crate::ime::{HardwareKeyStroke, KeyCode};
        use crate::writer::{diff_kind_at, DiffKind};

        let (mut app, root) = test_app("split_diff_navigation");
        let primary_id = app.current_draft_id().to_string();
        // Left (.bak / Secondary): paragraph 3 carries a lone '\r', so
        // ParagraphTree sees 5 paragraphs while the layout cache sees 6.
        let bak_text = "共通の行\n変更前の文です\n間隔の行\n孤立CR前の文\r続きは変更前\n末尾行";
        // Right (Primary): paragraphs 1 and 3 modified (3 via the '\r'
        // sub-paragraphs), everything else equal.
        let primary_text = "共通の行\n変更後の文です\n間隔の行\n孤立CR前の文\r続きは変更後\n末尾行";
        fs::write(
            root.root().join("drafts").join(format!("{primary_id}.bak")),
            bak_text,
        )
        .unwrap();
        app.doc_buffer_mut().set_text(primary_text, Some(0), true);
        app.update_config(|config| config.ime.japanese_mode = false);

        let alt_page_down = alt_stroke(KeyCode::PageDown);
        let alt_page_up = alt_stroke(KeyCode::PageUp);

        // Outside split-diff, Alt+PageDown keeps its legacy meaning
        // (plain paging): the cursor does not move and no diff jump
        // state is created.
        app.handle_key_stroke(alt_page_down);
        assert_eq!(app.doc_buffer().cursor(), 0);
        assert!(app.diff_current_hunk.is_none());
        app.viewport_mut().reset_to_cursor();

        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
            RefreshMode::ForceFull
        );
        assert!(app.is_split_diff_active());
        let secondary_doc_id = app.pane(PaneId::Secondary).document_id;

        let right_para1 = primary_text.find("変更後の文です").unwrap();
        let left_para1 = bak_text.find("変更前の文です").unwrap();
        let right_para3 = primary_text.find("孤立CR前の文").unwrap();
        let left_para3 = bak_text.find("孤立CR前の文").unwrap();

        // First jump: cursor paragraph 0 -> first Modified hunk on both
        // panes, with the progress notice.
        assert_eq!(
            app.handle_key_stroke(alt_page_down),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), right_para1);
        assert_eq!(
            app.document(secondary_doc_id).unwrap().buffer.cursor(),
            left_para1
        );
        assert_eq!(app.status_notice(), Some("差分 1/2"));

        // Second jump: the lone-'\r' Modified paragraph. The byte-offset
        // bridge lands on tree paragraph 3 (not layout paragraph 4/5).
        assert_eq!(
            app.handle_key_stroke(alt_page_down),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), right_para3);
        assert_eq!(
            app.document(secondary_doc_id).unwrap().buffer.cursor(),
            left_para3
        );
        assert_eq!(app.status_notice(), Some("差分 2/2"));

        // Third jump: already at the last diff — stay, same progress.
        assert_eq!(
            app.handle_key_stroke(alt_page_down),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), right_para3);
        assert_eq!(app.status_notice(), Some("差分 2/2"));

        // Walk back through the list.
        assert_eq!(app.handle_key_stroke(alt_page_up), RefreshMode::QualityGc16);
        assert_eq!(app.doc_buffer().cursor(), right_para1);
        assert_eq!(app.status_notice(), Some("差分 1/2"));
        assert_eq!(app.handle_key_stroke(alt_page_up), RefreshMode::QualityGc16);
        assert_eq!(app.doc_buffer().cursor(), right_para1);
        assert_eq!(app.status_notice(), Some("差分 1/2"));

        // Synchronized scrolling follows the active cursor paragraph:
        // parking the Primary cursor at the last paragraph aligns the
        // Secondary viewport to the corresponding (equal) paragraph.
        let last_para = primary_text.find("末尾行").unwrap();
        app.doc_buffer_mut().move_cursor(last_para, false);
        app.sync_split_diff_other_viewport();
        {
            let secondary_pane = app.pane(PaneId::Secondary);
            let (layout_para, _) = secondary_pane
                .layout_cache
                .byte_to_para(bak_text.find("末尾行").unwrap());
            let expected_unit = secondary_pane
                .layout_cache
                .paragraph_info(layout_para)
                .unwrap()
                .para_start_unit;
            assert_eq!(
                secondary_pane.viewport.manual_start_unit,
                Some(expected_unit)
            );
        }

        // Touch/keyboard paging sync: after a real render gives both
        // viewports their page metrics, PageDown on the Primary must
        // drag the Secondary viewport to the mapped paragraph.
        let fb = crate::display::EinkDisplay::open().unwrap();
        app.doc_buffer_mut().move_cursor(0, false);
        app.viewport_mut().reset_to_cursor();
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::PageDown)),
            RefreshMode::QualityGc16
        );
        assert!(app.viewport().manual_start_unit.is_some());
        assert!(app
            .pane(PaneId::Secondary)
            .viewport
            .manual_start_unit
            .is_some());
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        {
            // The Secondary's displayed first paragraph is the diff-map
            // of the Primary's displayed first paragraph (byte-bridged).
            let primary_displayed = app.viewport().last_displayed_start_unit;
            let layout_para = app.layout_cache().unit_to_para(primary_displayed).para_idx;
            let info = app.layout_cache().paragraph_info(layout_para).unwrap();
            let primary_tree_para = app
                .doc_buffer()
                .paragraph_tree()
                .para_idx_at_byte(info.para_start_byte);
            let hunks = app.split_diff_hunks().to_vec();
            let mapped = crate::writer::map_para_across_diff(&hunks, false, primary_tree_para);
            let other_tree = app
                .document(secondary_doc_id)
                .unwrap()
                .buffer
                .paragraph_tree()
                .clone();
            let mapped_byte = if mapped >= other_tree.para_count() {
                other_tree.byte_len()
            } else {
                other_tree.paragraph_meta(mapped).0
            };
            let secondary_pane = app.pane(PaneId::Secondary);
            let (other_layout_para, _) = secondary_pane.layout_cache.byte_to_para(mapped_byte);
            let expected_unit = secondary_pane
                .layout_cache
                .paragraph_info(other_layout_para)
                .unwrap()
                .para_start_unit;
            assert_eq!(
                secondary_pane.viewport.last_displayed_start_unit,
                expected_unit.min(
                    secondary_pane
                        .layout_cache
                        .total_units()
                        .saturating_sub(secondary_pane.viewport.last_units_per_page.max(1))
                )
            );
        }

        // Editing the Primary invalidates the Secondary's draw stamp via
        // the diff cache key (no stale diff marks survive via the
        // inactive-pane preservation shortcut).
        app.render_and_flush(&fb, RefreshMode::ForceFull);
        let stamp_before = app
            .pane(PaneId::Secondary)
            .last_drawn_stamp
            .expect("secondary pane stamped after split render");
        let rendered_before = app.rendered_native_gray.clone();
        let insert_at = primary_text.find("変更後の文です").unwrap() + "変更後の文です".len();
        app.doc_buffer_mut().move_cursor(insert_at, false);
        assert_eq!(
            app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::X)),
            RefreshMode::QualityGc16
        );
        assert!(app
            .doc_buffer()
            .to_string_full()
            .contains("変更後の文ですx"));
        let stamp_mid = app
            .pane(PaneId::Secondary)
            .last_drawn_stamp
            .expect("stamp still recorded before re-render");
        assert_eq!(stamp_mid.diff_key, stamp_before.diff_key);
        app.render_and_flush(&fb, RefreshMode::QualityGc16);
        let stamp_after = app
            .pane(PaneId::Secondary)
            .last_drawn_stamp
            .expect("secondary pane re-stamped after edit render");
        assert_ne!(stamp_after.diff_key, stamp_before.diff_key);
        assert_ne!(
            stamp_after.diff_key.unwrap().5,
            stamp_before.diff_key.unwrap().5,
            "right (Primary) edit version must be in the secondary stamp"
        );
        assert!(stamp_after.diff_enabled);
        assert_ne!(app.rendered_native_gray, rendered_before);
        // The paragraph is still reported Modified after the edit.
        let hunks = app.split_diff_hunks().to_vec();
        assert_eq!(diff_kind_at(&hunks, false, 1), Some(DiffKind::Modified));

        stop_test_app(app, root);
    }

    #[test]
    fn split_diff_jump_and_pane_switch_preserve_other_viewport() {
        use crate::ime::KeyCode;
        use crate::writer::DiffKind;

        // Phase 4C review P0 regression: jumping to a pure Deleted hunk
        // from the Primary must leave the Secondary parked on the
        // deleted paragraphs; a post-jump viewport sync would map the
        // Primary's right-side anchor (the following Equal paragraph)
        // across the diff and scroll the deleted block away. The same
        // holds symmetrically for a pure Inserted hunk from the
        // Secondary, and Ctrl+W focus switches must not drag either
        // pane's viewport.
        let (mut app, root) = test_app("split_diff_jump_viewport");
        let primary_id = app.current_draft_id().to_string();
        // Left (.bak): a three-paragraph pure Deleted block at 1..4.
        let bak_text = "共通行\n削除行一\n削除行二\n削除行三\n間隔行\n末尾行";
        // Right (current): after 間隔行 a two-paragraph pure Inserted
        // block (so the diff has Deleted, Equal, Inserted, Equal hunks).
        let primary_text = "共通行\n間隔行\n新規行一\n新規行二\n末尾行";
        fs::write(
            root.root().join("drafts").join(format!("{primary_id}.bak")),
            bak_text,
        )
        .unwrap();
        app.doc_buffer_mut().set_text(primary_text, Some(0), true);
        app.update_config(|config| config.ime.japanese_mode = false);

        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::B)),
            RefreshMode::ForceFull
        );
        assert!(app.is_split_diff_active());
        let secondary_doc_id = app.pane(PaneId::Secondary).document_id;

        let hunks = app.split_diff_hunks().to_vec();
        let deleted_idx = hunks
            .iter()
            .position(|h| h.kind == DiffKind::Deleted)
            .expect("pure Deleted hunk");
        let inserted_idx = hunks
            .iter()
            .position(|h| h.kind == DiffKind::Inserted)
            .expect("pure Inserted hunk");
        let deleted = hunks[deleted_idx].clone();
        let inserted = hunks[inserted_idx].clone();
        assert_eq!(deleted.left_paras, 1..4);
        assert_eq!(deleted.right_paras, 1..1);
        assert_eq!(inserted.left_paras, 5..5);
        assert_eq!(inserted.right_paras, 2..4);

        let left_deleted_start = bak_text.find("削除行一").unwrap();
        let right_anchor = primary_text.find("間隔行").unwrap();
        let left_inserted_anchor = bak_text.find("末尾行").unwrap();
        let right_inserted_start = primary_text.find("新規行一").unwrap();

        // Primary -> Alt+PageDown lands on the Deleted hunk: Secondary
        // cursor at left_paras.start and its viewport untouched (no
        // manual override from the Primary-side anchor mapping).
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::PageDown)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), right_anchor);
        assert_eq!(
            app.document(secondary_doc_id).unwrap().buffer.cursor(),
            left_deleted_start
        );
        assert_eq!(app.pane(PaneId::Secondary).cursor, left_deleted_start);
        assert_eq!(
            app.pane(PaneId::Secondary).viewport.manual_start_unit,
            None,
            "jump to Deleted must not be overridden by a viewport sync"
        );
        assert_eq!(app.pane(PaneId::Primary).viewport.manual_start_unit, None);
        let primary_cursor_after_jump = app.pane(PaneId::Primary).cursor;
        let secondary_cursor_after_jump = app.pane(PaneId::Secondary).cursor;

        // Ctrl+W focus switch must not change either pane's viewport or
        // cursor (the arrived-at Deleted block stays on screen).
        assert_eq!(
            app.handle_key_stroke(ctrl_stroke(KeyCode::W)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.active_pane, PaneId::Secondary);
        assert_eq!(app.pane(PaneId::Primary).cursor, primary_cursor_after_jump);
        assert_eq!(
            app.pane(PaneId::Secondary).cursor,
            secondary_cursor_after_jump
        );
        assert_eq!(app.pane(PaneId::Primary).viewport.manual_start_unit, None);
        assert_eq!(app.pane(PaneId::Secondary).viewport.manual_start_unit, None);

        // Symmetric case: from the Secondary, Alt+PageDown lands on the
        // pure Inserted hunk; the Primary (which owns the new
        // paragraphs) must keep its viewport at the hunk start.
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::PageDown)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), left_inserted_anchor);
        assert_eq!(
            app.document(app.pane(PaneId::Primary).document_id)
                .unwrap()
                .buffer
                .cursor(),
            right_inserted_start
        );
        assert_eq!(app.pane(PaneId::Primary).cursor, right_inserted_start);
        assert_eq!(
            app.pane(PaneId::Primary).viewport.manual_start_unit,
            None,
            "jump to Inserted must not be overridden by a viewport sync"
        );
        assert_eq!(app.pane(PaneId::Secondary).viewport.manual_start_unit, None);

        // And back: Alt+PageUp re-parks both panes on the Deleted hunk.
        assert_eq!(
            app.handle_key_stroke(alt_stroke(KeyCode::PageUp)),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), left_deleted_start);
        assert_eq!(app.pane(PaneId::Primary).cursor, right_anchor);
        assert_eq!(app.pane(PaneId::Primary).viewport.manual_start_unit, None);
        assert_eq!(app.pane(PaneId::Secondary).viewport.manual_start_unit, None);

        stop_test_app(app, root);
    }

    #[test]
    fn secondary_flag_menu_action_opens_draft_in_secondary_pane() {
        use crate::hardware::KoboHardware;
        use crate::ui::MenuTouchAction;

        let (mut app, root) = test_app("menu_secondary_open");
        let primary_id = app.current_draft_id().to_string();
        app.drafts.save_draft("other.txt", "別の原稿です").unwrap();
        let mut hw = KoboHardware::detect();

        // Flip the flag: menu stays open, split still off.
        app.menu_open = true;
        app.active_tab = MenuTab::Draft;
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::ToggleOpenDraftInSecondary, &mut hw),
            RefreshMode::QualityGc16
        );
        assert!(app.menu_open);
        assert!(app.menu_open_draft_in_secondary);
        assert!(!app.split_enabled);
        assert!(app.build_menu_state().open_draft_in_secondary);

        // Opening via the action enables split with the target in the
        // Secondary pane; Primary is untouched.
        assert_eq!(
            app.apply_menu_action(
                MenuTouchAction::OpenDraftInSecondary("other.txt".to_string()),
                &mut hw,
            ),
            RefreshMode::ForceFull
        );
        assert!(!app.menu_open);
        // Review P1: the one-shot flag resets after a successful open.
        assert!(!app.menu_open_draft_in_secondary);
        assert!(!app.build_menu_state().open_draft_in_secondary);
        assert!(app.split_enabled);
        assert!(!app.is_split_diff_active());
        assert_eq!(
            app.document(app.pane(PaneId::Primary).document_id)
                .unwrap()
                .draft_id,
            primary_id
        );
        assert_eq!(
            app.document(app.pane(PaneId::Secondary).document_id)
                .unwrap()
                .draft_id,
            "other.txt"
        );
        assert_eq!(app.documents.len(), 2);

        // The workspace diff button toggles diff mode in this split.
        app.menu_open = true;
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::ToggleSplitDiff, &mut hw),
            RefreshMode::ForceFull
        );
        assert!(!app.menu_open);
        assert!(app.is_split_diff_active());
        assert!(app.build_menu_state().split_diff_enabled);
        app.menu_open = true;
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::ToggleSplitDiff, &mut hw),
            RefreshMode::ForceFull
        );
        assert!(!app.is_split_diff_active());

        // Closing split releases the secondary document.
        assert_eq!(app.toggle_split_screen(), RefreshMode::ForceFull);
        assert!(!app.split_enabled);
        assert_eq!(app.documents.len(), 1);

        stop_test_app(app, root);
    }

    #[test]
    fn outline_touch_routing_close_paging_jump_and_editor_focus() {
        use crate::hardware::KoboHardware;
        use crate::ui::{compute_outline_geometry, OutlineGeometry};

        use crate::config::ScreenOrientation;
        let (mut app, root) = test_app_with_native(
            "outline_touch",
            AppConfig {
                orientation: ScreenOrientation::Portrait0,
                ..AppConfig::default()
            },
            1072,
            1448,
        );
        let mut doc = String::new();
        for i in 1..=12 {
            doc.push_str(&format!("# 第{i}章\n本文{i}です\n"));
        }
        app.doc_buffer_mut().set_text(doc.clone(), None, true);
        assert_eq!(app.toggle_outline(), RefreshMode::ForceFull);
        assert!(app.outline_focused());
        let mut hw = KoboHardware::detect();
        let tap = |app: &mut WriterApp, hw: &mut KoboHardware, x: f32, y: f32| {
            let (nx, ny) =
                logical_to_native_tap(app.config.orientation, app.native_w, app.native_h, x, y);
            app.handle_touch_tap(nx, ny, hw)
        };
        let geometry = |app: &WriterApp| -> OutlineGeometry {
            compute_outline_geometry(
                1072,
                1448,
                app.outline_entries().len(),
                app.outline_page_start(),
            )
        };

        // Pagination: 12 entries over 8 rows/page. The cursor sits in
        // the last chapter, so the outline opens on page 2; prev/next
        // buttons page in both directions.
        let g = geometry(&app);
        assert_eq!(app.outline_entries().len(), 12);
        assert!(g.pagination_rect.is_some());
        assert_eq!(app.outline_page_start(), g.per_page);
        let prev = g.prev_rect.unwrap();
        assert_eq!(
            tap(&mut app, &mut hw, prev.center_x(), prev.center_y()),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.outline_page_start(), 0);
        let g = geometry(&app);
        let next = g.next_rect.unwrap();
        assert_eq!(
            tap(&mut app, &mut hw, next.center_x(), next.center_y()),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.outline_page_start(), g.per_page);

        // Tapping the first row of page 2 jumps to that heading.
        let g = geometry(&app);
        let row = g.row_rect(0);
        let target_start = app.outline_entries()[g.page_start].start_byte;
        assert_eq!(
            tap(&mut app, &mut hw, row.center_x(), row.center_y()),
            RefreshMode::QualityGc16
        );
        assert_eq!(app.doc_buffer().cursor(), target_start);
        assert!(!app.outline_focused());
        assert!(app.outline_open());

        // Editor-focused tap in the page-next zone (left 28% in
        // vertical-RL) pages the primary viewport.
        let g = geometry(&app);
        let zone_x = g.editor.left + g.editor.width() * 0.1;
        assert_eq!(
            tap(&mut app, &mut hw, zone_x, g.editor.center_y()),
            RefreshMode::QualityGc16
        );
        assert!(app.viewport().manual_start_unit.is_some());

        // Refocus the outline, then an editor tap only returns focus
        // (the manual page position must not change).
        assert_eq!(app.toggle_outline(), RefreshMode::QualityGc16);
        assert!(app.outline_focused());
        let manual_before = app.viewport().manual_start_unit;
        let g = geometry(&app);
        assert_eq!(
            tap(&mut app, &mut hw, g.editor.center_x(), g.editor.center_y()),
            RefreshMode::QualityGc16
        );
        assert!(!app.outline_focused());
        assert_eq!(app.viewport().manual_start_unit, manual_before);

        // Panel background (title bar away from ×) focuses the outline.
        let g = geometry(&app);
        assert_eq!(
            tap(
                &mut app,
                &mut hw,
                g.title_rect.left + 30.0,
                g.title_rect.center_y()
            ),
            RefreshMode::QualityGc16
        );
        assert!(app.outline_focused());

        // × closes the outline with a full refresh.
        let g = geometry(&app);
        assert_eq!(
            tap(
                &mut app,
                &mut hw,
                g.close_rect.center_x(),
                g.close_rect.center_y()
            ),
            RefreshMode::ForceFull
        );
        assert!(!app.outline_open());
        assert!(!app.outline_focused());

        stop_test_app(app, root);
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
        assert!(!app.has_dirty_since());

        app.update_config(|config| config.font_size_px = saved_font_size);
        assert!(!app.config_dirty);
        assert!(!app.config_path.exists());
        stop_test_app(app, root);
    }

    #[test]
    fn first_edit_after_idle_waits_for_a_full_autosave_period() {
        let (mut app, root) = test_app("autosave_period");
        let draft_path = root.root().join("drafts").join(app.current_draft_id());
        app.active_document_mut().dirty_since = None;
        app.doc_buffer_mut().insert("first");
        app.mark_doc_dirty();

        app.tick_timers();
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");
        assert!(app.doc_dirty());

        app.active_document_mut().dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "first");
        assert!(!app.doc_dirty());
        stop_test_app(app, root);
    }

    #[test]
    fn flushing_an_edit_undone_to_the_saved_content_skips_disk_write() {
        let (mut app, root) = test_app("undo_to_saved");
        let draft_path = root.root().join("drafts").join(app.current_draft_id());
        let modified = fs::metadata(&draft_path).unwrap().modified().unwrap();
        app.doc_buffer_mut().insert("temporary");
        app.mark_doc_dirty();
        assert!(app.doc_buffer_mut().undo());
        app.mark_doc_dirty();

        assert!(app.flush_all_dirty(FlushOptions::forced(false)));
        assert!(!app.doc_dirty());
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
        let draft_path = root.root().join("drafts").join(app.current_draft_id());

        app.doc_buffer_mut().insert("version1");
        app.mark_doc_dirty();
        app.active_document_mut().dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers(); // submits snapshot "version1" to the worker

        // Type while the background write is (or may be) in flight.
        app.doc_buffer_mut().insert("X");
        app.mark_doc_dirty();
        app.drain_in_flight_save();

        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "version1");
        assert!(app.doc_dirty(), "in-flight edit must not be swallowed");

        app.active_document_mut().dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "version1X");
        assert!(!app.doc_dirty());
        stop_test_app(app, root);
    }

    #[test]
    fn sync_save_and_draft_switch_drain_inflight_async_save_safely() {
        use crate::hardware::KoboHardware;
        use crate::ui::MenuTouchAction;

        let (mut app, root) = test_app("async_drain_switch");
        app.enable_async_autosave();
        let first_id = app.current_draft_id().to_string();
        let first_path = root.root().join("drafts").join(&first_id);
        app.drafts.save_draft("other.txt", "other-content").unwrap();

        app.doc_buffer_mut().insert("draft-one");
        app.mark_doc_dirty();
        app.active_document_mut().dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers(); // background job in flight for draft-one

        // Ctrl+S-style synchronous flush must fence the background writer.
        let flush = app.flush_and_save_draft_result(false);
        assert!(flush.manuscript_saved());
        assert_eq!(fs::read_to_string(&first_path).unwrap(), "draft-one");

        // SelectDraft must also drain before switching buffers.
        app.doc_buffer_mut().insert("-more");
        app.mark_doc_dirty();
        app.active_document_mut().dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        let mut hw = KoboHardware::detect();
        app.apply_menu_action(
            MenuTouchAction::SelectDraft("other.txt".to_string()),
            &mut hw,
        );
        assert_eq!(app.current_draft_id(), "other.txt");
        assert_eq!(app.doc_buffer().text().as_ref(), "other-content");
        assert_eq!(fs::read_to_string(&first_path).unwrap(), "draft-one-more");
        stop_test_app(app, root);
    }

    #[test]
    fn async_autosave_failure_sets_error_notice_and_recovers_on_retry() {
        let (mut app, root) = test_app("async_failure_retry");
        app.enable_async_autosave();
        let draft_path = root.root().join("drafts").join(app.current_draft_id());
        let staging_blocker = root
            .root()
            .join("drafts")
            .join(format!("{}.tmp.save", app.current_draft_id()));
        fs::create_dir(&staging_blocker).unwrap();

        app.doc_buffer_mut().insert("will fail");
        app.mark_doc_dirty();
        app.active_document_mut().dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        app.drain_in_flight_save();
        assert!(app.doc_dirty());
        assert!(app.save_error_notice().is_some());
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "");

        fs::remove_dir(&staging_blocker).unwrap();
        app.flush_retry_after = None;
        app.active_document_mut().dirty_since = Some(Instant::now() - AUTOSAVE_INTERVAL);
        app.tick_timers();
        app.drain_in_flight_save();
        assert_eq!(fs::read_to_string(&draft_path).unwrap(), "will fail");
        assert!(!app.doc_dirty());
        assert!(app.save_error_notice().is_none());
        stop_test_app(app, root);
    }

    #[test]
    fn unified_flush_persists_draft_learning_and_config_then_clears_dirty() {
        let (mut app, root) = test_app("flush_all");
        app.doc_buffer_mut().insert("manuscript");
        app.mark_doc_dirty();
        app.update_config(|config| config.font_size_px += 2);
        app.ime
            .kkc_engine
            .user_store
            .record_selection("かな", "仮名");

        assert!(app.flush_all_dirty(FlushOptions::forced(false)));
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(app.current_draft_id())).unwrap(),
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
        assert!(!app.doc_dirty());
        assert!(!app.config_dirty);
        assert!(!app.ime.kkc_engine.user_store.is_learning_dirty());
        assert!(!app.has_dirty_since());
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
        app.doc_buffer_mut().insert("saved despite config error");
        app.mark_doc_dirty();
        app.update_config(|config| config.font_size_px += 2);

        assert!(!app.flush_all_dirty(FlushOptions::forced(false)));
        assert!(!app.doc_dirty());
        assert!(app.config_dirty);
        assert!(app.has_dirty_since());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(app.current_draft_id())).unwrap(),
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
        assert!(app.has_dirty_since());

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
        assert_eq!(app.doc_buffer().text(), "");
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
        assert_eq!(app.doc_buffer().text(), "");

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
        assert_eq!(app.doc_buffer().text(), "@");

        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Kana));
        assert!(app.config.ime.japanese_mode);
        app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
        assert_eq!(app.doc_buffer().text(), "@ ");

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
        assert!(app.has_dirty_since());

        app.handle_key_stroke(HardwareKeyStroke::with_mods(
            KeyCode::Space,
            false,
            true,
            false,
        ));
        assert!(app.config.ime.japanese_mode);
        assert_eq!(app.config.ime.mode_badge(), "あ");
        assert!(!app.config_dirty);
        assert!(!app.has_dirty_since());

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
        assert_eq!(app.doc_buffer().text(), "");
        assert!(!app.doc_dirty());

        let refresh = app.apply_menu_action(MenuTouchAction::SetJapaneseMode(false), &mut hw);
        assert_eq!(refresh, RefreshMode::QualityGc16);
        assert_eq!(app.ime.phase(), ImePhase::Idle);
        assert_eq!(app.doc_buffer().text(), "か");
        assert!(app.doc_dirty());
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
        assert_eq!(app.doc_buffer().text(), "か@");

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
        assert_eq!(app.doc_buffer().text(), "か@ ");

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
        use crate::bluetooth::BtDeviceRow;
        use crate::input::SysfsKeyboardNode;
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
        let original_id = app.current_draft_id().to_string();
        app.drafts.save_draft("other.txt", "別原稿").unwrap();
        fs::create_dir(&app.config_path).unwrap();

        app.doc_buffer_mut().insert("第一原稿の本文");
        app.mark_doc_dirty();
        app.menu_open = true;
        let refresh = app.apply_menu_action(
            MenuTouchAction::SelectDraft("other.txt".to_string()),
            &mut hw,
        );
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert!(!app.menu_open);
        assert_eq!(app.current_draft_id(), "other.txt");
        assert_eq!(app.doc_buffer().text(), "別原稿");
        assert!(!app.doc_dirty());
        assert!(app.save_error_notice().is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&original_id)).unwrap(),
            "第一原稿の本文"
        );
        let select_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
        assert!(select_notice.contains("設定の保存失敗"));
        assert!(select_notice.contains("原稿は保存済"));

        app.doc_buffer_mut().insert("追記");
        app.mark_doc_dirty();
        app.menu_open = true;
        let refresh = app.apply_menu_action(MenuTouchAction::SaveCurrentDraft, &mut hw);
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert!(!app.menu_open);
        assert!(!app.doc_dirty());
        assert!(app.save_error_notice().is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join("other.txt")).unwrap(),
            "別原稿追記"
        );
        let save_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
        assert!(save_notice.contains("保存しました"));
        assert!(save_notice.contains("設定の保存失敗"));
        assert!(!save_notice.contains("保存に失敗しました"));

        app.doc_buffer_mut().insert("さらに追記");
        app.mark_doc_dirty();
        app.menu_open = true;
        let prev_id = app.current_draft_id().to_string();
        let refresh = app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw);
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert!(!app.menu_open);
        assert_ne!(app.current_draft_id(), prev_id);
        assert_eq!(app.doc_buffer().text(), "");
        assert!(!app.doc_dirty());
        assert!(app.save_error_notice().is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&prev_id)).unwrap(),
            "別原稿追記さらに追記"
        );
        let new_notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
        assert!(new_notice.starts_with("新規原稿:"));
        assert!(new_notice.contains("設定の保存失敗"));

        app.doc_buffer_mut().insert("終了前保存");
        app.mark_doc_dirty();
        app.menu_open = true;
        let new_id = app.current_draft_id().to_string();
        let refresh = app.apply_menu_action(MenuTouchAction::ConfirmExit, &mut hw);
        assert_eq!(refresh, RefreshMode::None);
        assert!(app.exit_requested);
        assert_eq!(app.exit_reason, Some(ExitReason::ReturnToKobo));
        assert!(!app.exit_save_failure_confirmed);
        assert!(app.save_error_notice().is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&new_id)).unwrap(),
            "終了前保存"
        );
        stop_test_app(app, root);

        // 2. learned_freq.tsv 書き込み不能時: 同様に原稿切替・新規作成・終了を阻まない
        let (mut app, root) = test_app("aux_failure_learning");
        let mut hw = KoboHardware::detect();
        let first_id = app.current_draft_id().to_string();
        app.drafts.save_draft("other.txt", "別原稿").unwrap();
        fs::create_dir(root.root().join("dict").join("learned_freq.tsv")).unwrap();

        app.ime
            .kkc_engine
            .user_store
            .record_selection("かな", "仮名");
        app.doc_buffer_mut().insert("学習失敗時保存");
        app.mark_doc_dirty();
        app.menu_open = true;
        let refresh = app.apply_menu_action(
            MenuTouchAction::SelectDraft("other.txt".to_string()),
            &mut hw,
        );
        assert_eq!(refresh, RefreshMode::ForceFull);
        assert_eq!(app.current_draft_id(), "other.txt");
        assert!(app.save_error_notice().is_none());
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join(&first_id)).unwrap(),
            "学習失敗時保存"
        );
        let notice = app.status_notice.as_ref().map(|(s, _)| s.as_str()).unwrap();
        assert!(notice.contains("学習辞書の保存失敗"));
        assert!(notice.contains("原稿は保存済"));

        app.doc_buffer_mut().insert("追記");
        app.mark_doc_dirty();
        app.menu_open = true;
        assert_eq!(
            app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw),
            RefreshMode::ForceFull
        );
        assert_ne!(app.current_draft_id(), "other.txt");
        assert_eq!(
            fs::read_to_string(root.root().join("drafts").join("other.txt")).unwrap(),
            "別原稿追記"
        );

        app.doc_buffer_mut().insert("終了");
        app.mark_doc_dirty();
        let third_id = app.current_draft_id().to_string();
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
        rec_app.doc_buffer_mut().insert("追記");
        rec_app.mark_doc_dirty();
        rec_app.update_config(|config| config.font_size_px += 2);
        assert!(rec_app.has_pending_recovery());
        assert!(rec_app.accept_current_recovery());
        assert!(!rec_app.has_pending_recovery());
        assert_eq!(rec_app.current_draft_id(), "note.txt");
        assert_eq!(rec_app.doc_buffer().text(), "復旧版");
        assert_eq!(
            fs::read_to_string(drafts_dir.join("current.txt")).unwrap(),
            "現原稿追記"
        );
        assert!(rec_app.save_error_notice().is_none());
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
        let original_id = app.current_draft_id().to_string();
        app.drafts.save_draft("other.txt", "別原稿").unwrap();

        app.doc_buffer_mut().insert("unsaved work");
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
        assert_eq!(app.current_draft_id(), original_id);
        assert_eq!(app.doc_buffer().text(), "unsaved work");
        assert!(app.doc_dirty());
        assert!(app
            .save_error_notice()
            .is_some_and(|s| s.contains("保存失敗(未保存)")));
        assert!(app
            .status_notice
            .as_ref()
            .is_some_and(|(s, _)| s.contains("保存失敗(未保存)")));

        app.menu_open = true;
        let refresh = app.apply_menu_action(MenuTouchAction::CreateNewDraft, &mut hw);
        assert_eq!(refresh, RefreshMode::QualityGc16);
        assert!(!app.menu_open);
        assert_eq!(app.current_draft_id(), original_id);
        assert_eq!(app.doc_buffer().text(), "unsaved work");
        assert!(app.doc_dirty());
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
        rec_app.doc_buffer_mut().insert("未保存編集");
        rec_app.mark_doc_dirty();
        fs::create_dir(drafts_dir.join("current.txt.tmp.save")).unwrap();

        assert!(!rec_app.accept_current_recovery());
        assert!(rec_app.has_pending_recovery());
        assert_eq!(rec_app.current_draft_id(), "current.txt");
        assert_eq!(rec_app.doc_buffer().text(), "元原稿未保存編集");
        assert!(rec_app.doc_dirty());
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
        assert_eq!(app.current_draft_id(), "note.txt");

        app.defer_current_recovery();
        assert!(!app.has_pending_recovery());

        app.doc_buffer_mut().insert("追記");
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

        app.doc_buffer_mut().insert("さらに追記");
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
