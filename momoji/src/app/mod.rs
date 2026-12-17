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
        let (doc_id, cursor, anchor) = {
            let pane = self.pane(pane_id);
            (pane.document_id, pane.cursor, pane.selection_anchor)
        };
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
mod tests;
