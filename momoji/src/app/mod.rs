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
use crate::ui::{CandidateBarLayout, MenuTab, WriterViewport};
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
