//! Phase 4A multi-document / dual-pane state types.
//!
//! `DocumentState` owns everything tied to one manuscript file (buffer,
//! draft id, dirty flag + quiet-period start, persisted-state marker,
//! save-error notice, read-only flag). `PaneState` owns everything tied to
//! one editor window (which document it shows, its independent cursor /
//! selection, viewport, layout cache, phantom-deletion transient).
//!
//! Anti-split-brain invariant: panes reference documents by
//! [`DocumentId`]; two panes opened on the same `draft_id` always resolve
//! to the same `DocumentId` and therefore share one buffer instance.
//! Same-document panes keep independent cursors: the shared buffer's
//! cursor/selection always mirrors the *active* pane, while the inactive
//! pane's cursor is translated through `BufferEdit`s (see
//! `WriterApp::sync_pane_with_document`).

use crate::kernel::RectF;
use crate::ui::WriterViewport;
use crate::writer::wal::{WAL_DATA_OFFSET, WAL_MIN_FILE_BYTES};
use crate::writer::{
    translate_position_through_edit, DiffHunk, DocHash, DocumentSnapshot, InlineDiffCache,
    OutlineEntry, PaneLayoutCache, ParagraphTree, PhantomDeletionGap, WriterDocumentBuffer,
};
use std::time::Instant;

use super::RefreshMode;

/// Stable identity of an open document within a workspace session.
pub type DocumentId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PaneId {
    Primary,
    Secondary,
}

impl PaneId {
    pub const ALL: [Self; 2] = [Self::Primary, Self::Secondary];

    pub fn other(self) -> Self {
        match self {
            Self::Primary => Self::Secondary,
            Self::Secondary => Self::Primary,
        }
    }

    pub fn index(self) -> usize {
        match self {
            Self::Primary => 0,
            Self::Secondary => 1,
        }
    }

    pub fn from_index(index: usize) -> Self {
        if index == 0 {
            Self::Primary
        } else {
            Self::Secondary
        }
    }
}

/// One open manuscript: file identity plus its edit/save state.
pub struct DocumentState {
    pub id: DocumentId,
    pub draft_id: String,
    pub buffer: WriterDocumentBuffer,
    dirty: bool,
    read_only: bool,
    save_error_notice: Option<String>,
    /// Start of this document's 30-second silent-flush quiet period.
    dirty_since: Option<Instant>,
    /// Most recent edit moment while dirty (large-document autosave
    /// idle trigger). Initialized from `dirty_since` at construction
    /// and refreshed on every dirty marking.
    last_edit_at: Option<Instant>,
    /// `(doc_generation, content_state_id)` of the last persisted state;
    /// `(0, 0)` means nothing was ever persisted for this buffer.
    last_saved_state: (u64, u64),
    /// Snapshot of the last content known to be durably persisted
    /// (main file after compaction, or main+WAL after an append).
    /// `None` until the document has a clean on-disk base.
    last_persisted_snapshot: Option<DocumentSnapshot>,
    /// `(byte_len, DocHash)` of the compacted main file (the WAL base
    /// fingerprint). `None` until a clean on-disk base exists.
    base_disk_fingerprint: Option<(u64, DocHash)>,
    /// Active slab epoch (0 = no slab on disk yet, >= 1 = pre-allocated slab).
    wal_epoch: u64,
    /// Frames written in the current epoch (0 = no uncompacted frame).
    wal_lsn: u64,
    /// Next frame write offset within the current slab.
    wal_write_offset: u64,
    /// Pre-allocated slab capacity (0 = no slab yet).
    wal_slab_capacity: u64,
}

impl DocumentState {
    /// A document whose buffer matches its on-disk persisted state:
    /// clean, no save error, with the buffer's current state recorded
    /// as the save point and disk base.
    pub fn open_clean(
        id: DocumentId,
        draft_id: String,
        buffer: WriterDocumentBuffer,
        read_only: bool,
    ) -> Self {
        Self {
            id,
            draft_id,
            last_saved_state: (buffer.doc_generation(), buffer.content_state_id()),
            last_persisted_snapshot: Some(buffer.snapshot()),
            base_disk_fingerprint: Some((
                u64::try_from(buffer.byte_len()).unwrap_or(u64::MAX),
                buffer.paragraph_tree().doc_hash(),
            )),
            buffer,
            dirty: false,
            read_only,
            save_error_notice: None,
            dirty_since: None,
            last_edit_at: None,
            wal_epoch: 0,
            wal_lsn: 0,
            wal_write_offset: WAL_DATA_OFFSET,
            wal_slab_capacity: 0,
        }
    }

    /// Startup fallback when the initial draft could not be loaded or
    /// created: an unsaved empty document carrying `save_error_notice`.
    /// `(0, 0)` means nothing was ever persisted, so `is_saved_state`
    /// stays false for the fresh buffer.
    pub fn new_unsaved_fallback(
        id: DocumentId,
        draft_id: String,
        buffer: WriterDocumentBuffer,
        save_error_notice: String,
        now: Instant,
    ) -> Self {
        Self {
            id,
            draft_id,
            buffer,
            dirty: true,
            read_only: false,
            save_error_notice: Some(save_error_notice),
            dirty_since: Some(now),
            last_edit_at: Some(now),
            last_saved_state: (0, 0),
            last_persisted_snapshot: None,
            base_disk_fingerprint: None,
            wal_epoch: 0,
            wal_lsn: 0,
            wal_write_offset: WAL_DATA_OFFSET,
            wal_slab_capacity: 0,
        }
    }

    /// Marks the document dirty at `now`: refreshes `last_edit_at` and
    /// starts the quiet period only when it is not already running.
    pub(crate) fn mark_dirty(&mut self, now: Instant) {
        self.dirty = true;
        self.last_edit_at = Some(now);
        if self.dirty_since.is_none() {
            self.dirty_since = Some(now);
        }
    }

    /// Restarts the quiet period at `now` (used when edits landed
    /// while a background save of an older snapshot was in flight).
    pub(crate) fn restart_dirty_timer(&mut self, now: Instant) {
        self.dirty = true;
        self.dirty_since = Some(now);
        self.last_edit_at = Some(now);
    }

    /// Clears every dirty marker and any save-error notice (the
    /// document's current content is durably persisted).
    pub(crate) fn mark_clean_and_clear_error(&mut self) {
        self.dirty = false;
        self.dirty_since = None;
        self.last_edit_at = None;
        self.save_error_notice = None;
    }

    /// Clears the dirty flag and timers but keeps `save_error_notice`
    /// (used by the explicit dirty-flag setter, whose clean direction
    /// never implied the error was resolved).
    pub(crate) fn clear_dirty_timers(&mut self) {
        self.dirty = false;
        self.dirty_since = None;
        self.last_edit_at = None;
    }

    /// Records a persistence failure: the document stays dirty with
    /// its existing quiet-period start (no delayed retry), and the
    /// error notice becomes visible.
    pub(crate) fn record_save_error(&mut self, msg: String) {
        self.dirty = true;
        self.save_error_notice = Some(msg);
    }

    /// Sets only the notice text, without touching dirty markers.
    /// For non-save errors (recovery/create failures) reported on a
    /// possibly clean document.
    pub(crate) fn set_save_error_notice(&mut self, msg: String) {
        self.save_error_notice = Some(msg);
    }

    /// Clears only the notice text (tick-autosave path after a
    /// successful synchronous flush).
    pub(crate) fn clear_save_error(&mut self) {
        self.save_error_notice = None;
    }

    /// O(1) "current content == last persisted content" check.
    pub fn is_saved_state(&self) -> bool {
        self.buffer.doc_generation() == self.last_saved_state.0
            && self.buffer.content_state_id() == self.last_saved_state.1
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn save_error_notice(&self) -> Option<&str> {
        self.save_error_notice.as_deref()
    }

    pub fn dirty_since(&self) -> Option<Instant> {
        self.dirty_since
    }

    pub fn last_edit_at(&self) -> Option<Instant> {
        self.last_edit_at
    }

    pub(super) fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub(super) fn record_saved_state(&mut self, doc_generation: u64, content_state_id: u64) {
        self.last_saved_state = (doc_generation, content_state_id);
    }

    pub(super) fn base_disk_fingerprint(&self) -> Option<(u64, DocHash)> {
        self.base_disk_fingerprint
    }

    pub(super) fn last_persisted_snapshot(&self) -> Option<&DocumentSnapshot> {
        self.last_persisted_snapshot.as_ref()
    }

    pub(super) fn wal_epoch(&self) -> u64 {
        self.wal_epoch
    }

    pub(super) fn wal_lsn(&self) -> u64 {
        self.wal_lsn
    }

    pub(super) fn wal_write_offset(&self) -> u64 {
        self.wal_write_offset
    }

    pub(super) fn wal_slab_capacity(&self) -> u64 {
        self.wal_slab_capacity
    }

    #[cfg(test)]
    pub(super) fn set_dirty_since_for_test(&mut self, since: Option<Instant>) {
        self.dirty_since = since;
    }

    #[cfg(test)]
    pub(super) fn clear_wal_base_for_test(&mut self) {
        self.last_persisted_snapshot = None;
        self.base_disk_fingerprint = None;
    }

    /// Records the current buffer state as the persisted save point.
    pub fn sync_last_saved_state(&mut self) {
        self.last_saved_state = (self.buffer.doc_generation(), self.buffer.content_state_id());
        self.buffer.mark_save_point();
    }

    /// Whether this document has WAL frames that have not yet been
    /// compacted into the main file.
    pub fn has_uncompacted_wal(&self) -> bool {
        self.wal_lsn > 0
    }

    /// Marks `snapshot` as fully compacted into the main file: it
    /// becomes both the last persisted snapshot and the disk base
    /// fingerprint, WAL counters reset, and the buffer save point
    /// syncs to the snapshot's (current) state.
    pub(crate) fn mark_compacted(&mut self, snapshot: DocumentSnapshot) {
        self.record_compacted_snapshot(snapshot, None, true);
    }

    /// Records a background-compacted `snapshot` as the new disk base:
    /// fingerprint and persisted snapshot advance to it, WAL frame
    /// counters reset, and the slab epoch/capacity follow `slab_state`
    /// (`Some((epoch, capacity))` keeps the reused slab, `None` means
    /// no slab). With `sync_save_point` the buffer save point advances
    /// to the snapshot's state; without it (typed-during-flight) the
    /// buffer has already moved past the snapshot and its save point
    /// must stay behind.
    pub(crate) fn record_compacted_snapshot(
        &mut self,
        snapshot: DocumentSnapshot,
        slab_state: Option<(u64, u64)>,
        sync_save_point: bool,
    ) {
        self.base_disk_fingerprint = Some((
            u64::try_from(snapshot.byte_len()).unwrap_or(u64::MAX),
            snapshot.doc_hash(),
        ));
        match slab_state {
            Some((next_epoch, slab_capacity)) => {
                self.wal_epoch = next_epoch;
                self.wal_slab_capacity = slab_capacity;
            }
            None => {
                self.wal_epoch = 0;
                self.wal_slab_capacity = 0;
            }
        }
        self.last_persisted_snapshot = Some(snapshot);
        self.wal_lsn = 0;
        self.wal_write_offset = WAL_DATA_OFFSET;
        if sync_save_point {
            self.sync_last_saved_state();
        }
    }

    /// Records a WAL-appended `snapshot`: it becomes the last
    /// persisted snapshot and the WAL counters advance to the frame
    /// the worker just wrote.
    pub(crate) fn record_wal_append(
        &mut self,
        snapshot: DocumentSnapshot,
        wal_epoch: u64,
        new_lsn: u64,
        new_write_offset: u64,
        slab_capacity: u64,
    ) {
        self.last_persisted_snapshot = Some(snapshot);
        self.wal_epoch = wal_epoch;
        self.wal_lsn = new_lsn;
        self.wal_write_offset = new_write_offset;
        self.wal_slab_capacity = slab_capacity;
    }

    /// Records that the buffer content fell back to the compacted disk
    /// base: the snapshot is persisted and every WAL counter resets.
    pub(crate) fn clear_wal_to_base(&mut self, snapshot: DocumentSnapshot) {
        self.last_persisted_snapshot = Some(snapshot);
        self.wal_epoch = 0;
        self.wal_lsn = 0;
        self.wal_write_offset = WAL_DATA_OFFSET;
        self.wal_slab_capacity = 0;
    }

    /// Records `snapshot` as the last persisted snapshot without
    /// touching WAL counters or the disk-base fingerprint.
    pub(crate) fn record_persisted_snapshot(&mut self, snapshot: DocumentSnapshot) {
        self.last_persisted_snapshot = Some(snapshot);
    }

    /// Clears the dirty markers when the buffer is back at its last
    /// persisted state (undone-to-saved edits need no disk write).
    /// Returns whether the markers were cleared.
    pub(crate) fn clear_dirty_if_saved(&mut self) -> bool {
        if !self.dirty || !self.is_saved_state() {
            return false;
        }
        if self.has_uncompacted_wal() && self.save_error_notice.is_some() {
            // A failed compaction is still outstanding for this
            // document: never silently wash away its dirty flag and
            // error notice just because the WAL content is saved.
            // (Undoing back to the WAL state with no error still
            // clears `dirty` normally.)
            return false;
        }
        // Back at the persisted content: no disk write is needed,
        // and any earlier save-error notice is obsolete too.
        self.mark_clean_and_clear_error();
        true
    }

    /// Emergency-WAL eligibility snapshot: when this dirty document
    /// is large enough and has a clean on-disk base, returns everything
    /// an emergency WAL append needs (previous persisted snapshot,
    /// base fingerprint, next LSN and current WAL placement).
    pub(crate) fn emergency_wal_context(&self) -> Option<EmergencyWalContext> {
        if !(self.dirty
            && self.buffer.byte_len() > WAL_MIN_FILE_BYTES
            && self.base_disk_fingerprint.is_some())
        {
            return None;
        }
        let (base_len, base_hash) = self.base_disk_fingerprint?;
        Some(EmergencyWalContext {
            prev_snapshot: self.last_persisted_snapshot.clone()?,
            base_len,
            base_hash,
            next_lsn: self.wal_lsn + 1,
            wal_epoch: self.wal_epoch,
            write_offset: self.wal_write_offset,
            slab_capacity: self.wal_slab_capacity,
        })
    }
}

/// Snapshot of the WAL fields an emergency append needs; see
/// [`DocumentState::emergency_wal_context`].
pub(crate) struct EmergencyWalContext {
    pub(crate) prev_snapshot: DocumentSnapshot,
    pub(crate) base_len: u64,
    pub(crate) base_hash: DocHash,
    pub(crate) next_lsn: u64,
    pub(crate) wal_epoch: u64,
    pub(crate) write_offset: u64,
    pub(crate) slab_capacity: u64,
}

/// Snapshot of everything that determined one pane's last *actually
/// rendered* body pixels. The inactive pane may
/// only be skipped during split rendering when the pane's current stamp
/// still equals this one. Updated exclusively at the end of a real
/// `render_split_pane` call — never by cursor synchronization, which runs
/// ahead of rendering and would otherwise mask intervening edits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneDrawStamp {
    pub document_id: DocumentId,
    pub doc_generation: u64,
    pub edit_version: u64,
    pub cursor: usize,
    pub selection_anchor: Option<usize>,
    pub manual_start_unit: Option<usize>,
    pub displayed_start_unit: usize,
    pub is_active: bool,
    pub has_ime_or_phantom: bool,
    pub body_rect: RectF,
    /// Phase 4C: split-diff on/off plus the diff cache key
    /// `(left_doc, gen, ver, right_doc, gen, ver)`. Editing the *other*
    /// pane changes the key, so this pane's diff marks redraw instead of
    /// preserving stale pixels.
    pub diff_enabled: bool,
    pub diff_key: Option<(DocumentId, u64, u64, DocumentId, u64, u64)>,
}

/// One editor window (Primary or Secondary) onto a [`DocumentState`].
pub struct PaneState {
    pub document_id: DocumentId,
    /// This pane's independent cursor (byte offset, grapheme-snapped).
    pub cursor: usize,
    pub selection_anchor: Option<usize>,
    pub viewport: WriterViewport,
    pub layout_cache: PaneLayoutCache,
    pub phantom_gap: Option<PhantomDeletionGap>,
    pub phantom_deadline: Option<Instant>,
    /// Document generation/edit version this pane's cursor was last
    /// synchronized against; edits past this point are translated through
    /// `BufferEdit` on the next sync.
    pub seen_generation: u64,
    pub seen_edit_version: u64,
    /// Set when layout refinement changed this pane's displayed page since
    /// its last render; forces a redraw of this pane in split mode.
    pub layout_refinement_dirty: bool,
    /// Stamp of this pane's last actually-rendered split body (see
    /// [`PaneDrawStamp`]); `None` until the pane is rendered in split mode.
    pub last_drawn_stamp: Option<PaneDrawStamp>,
}

impl PaneState {
    pub fn new(document_id: DocumentId, buffer: &WriterDocumentBuffer) -> Self {
        Self {
            document_id,
            cursor: buffer.cursor(),
            selection_anchor: buffer.selection_anchor(),
            viewport: WriterViewport::default(),
            layout_cache: PaneLayoutCache::new(),
            phantom_gap: None,
            phantom_deadline: None,
            seen_generation: buffer.doc_generation(),
            seen_edit_version: buffer.edit_version(),
            layout_refinement_dirty: false,
            last_drawn_stamp: None,
        }
    }

    /// Rebinds this pane to another document with a fresh viewport/layout
    /// cache and the document buffer's current cursor.
    pub fn reset_to_document(&mut self, document_id: DocumentId, buffer: &WriterDocumentBuffer) {
        self.document_id = document_id;
        self.cursor = buffer.cursor();
        self.selection_anchor = buffer.selection_anchor();
        self.viewport = WriterViewport::default();
        self.layout_cache = PaneLayoutCache::new();
        self.phantom_gap = None;
        self.phantom_deadline = None;
        self.seen_generation = buffer.doc_generation();
        self.seen_edit_version = buffer.edit_version();
        self.layout_refinement_dirty = false;
        self.last_drawn_stamp = None;
    }

    pub fn clear_phantom(&mut self) {
        self.phantom_gap = None;
        self.phantom_deadline = None;
    }
}

/// Phase 4B outline heading cache: the cached heading list plus its
/// selection/paging. Lives on `Workspace` independently of
/// `WorkspaceMode` so closing and reopening the outline keeps the
/// zero-recompute cache (only `focused` lives in the mode and is
/// dropped on close).
///
/// The cached `entries` are keyed by
/// `(DocumentId, doc_generation, edit_version)` in `cache_key`;
/// scrolling or refocusing never recomputes them.
#[derive(Debug, Default)]
pub struct OutlineCache {
    pub entries: Vec<OutlineEntry>,
    /// `(DocumentId, doc_generation, edit_version)` the cache was
    /// built for; `None` means never built.
    pub cache_key: Option<(DocumentId, u64, u64)>,
    /// Absolute index into `entries` of the selected heading.
    pub selected: usize,
    /// Absolute entry index at the top of the currently shown page.
    pub page_start: usize,
}

/// Phase 4C split-diff state: the paragraph-diff cache plus the hunk
/// index diff navigation last jumped to (reset on any cache rebuild,
/// so repeated Alt+PageUp/Down walks the diff list). Only meaningful
/// while split is enabled with distinct primary/secondary documents;
/// Secondary = left baseline, Primary = right current manuscript.
pub struct SplitDiffState {
    pub cache: DiffCache,
    pub current_hunk: Option<usize>,
}

/// Compile-time mutually-exclusive editor modes. Outline and split
/// (with or without diff comparison) can never be open together;
/// transitions go through the `enter_*`/`exit_*` methods on
/// `Workspace` so the four former flag-flip sites cannot diverge.
pub enum WorkspaceMode {
    Single,
    Outline {
        /// True when keyboard focus is in the outline list; false
        /// means focus is in the primary editor.
        focused: bool,
    },
    Split {
        diff: Option<SplitDiffState>,
    },
}

/// Phase 4C cache of the paragraph diff between the Secondary (left,
/// baseline) and Primary (right, current) documents. Keyed by both
/// documents' `(DocumentId, generation, edit_version)`; scrolling,
/// paging and cursor motion never recompute it — only a version change
/// (an edit) or a document switch does.
#[derive(Debug, Default)]
pub struct DiffCache {
    pub key: Option<(DocumentId, u64, u64, DocumentId, u64, u64)>,
    pub hunks: Vec<DiffHunk>,
    /// Tier-2 inline-diff memo (64 entries, self-keyed by paragraph
    /// hashes); cleared together with the Tier-1 hunks. Boxed so
    /// `WorkspaceMode::Split` stays small.
    pub inline_cache: Box<InlineDiffCache>,
    /// Bumped whenever the cache is rebuilt or diff mode toggles; part of
    /// the draw-stamp invalidation story alongside `key`.
    pub version: u64,
}

impl DiffCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.key = None;
        self.hunks.clear();
        self.inline_cache.clear();
        self.version = self.version.wrapping_add(1);
    }
}

/// Pure in-memory workspace: open documents, the two panes, pane
/// focus, and the mutually-exclusive editor modes (single / outline /
/// split±diff). Holds no I/O handles (`DraftRepository`, IME, Bluetooth,
/// hardware); cross-module coordination (flush-before-transition, IME
/// commit, ...) stays on `WriterApp`, which delegates here.
pub struct Workspace {
    pub documents: Vec<DocumentState>,
    /// [Primary, Secondary] window states.
    pub panes: [PaneState; 2],
    pub active_pane: PaneId,
    next_document_id: DocumentId,
    /// Mutually-exclusive editor mode (single / outline / split±diff).
    pub(super) mode: WorkspaceMode,
    /// Outline heading cache; survives mode transitions (see
    /// [`OutlineCache`]).
    pub outline_cache: OutlineCache,
    /// Monotonic `DiffCache::version` preservation: when a
    /// `SplitDiffState` is dropped, its (clear-bumped) version lands
    /// here so the next split-diff session continues the sequence
    /// instead of restarting at 0.
    pub(super) diff_version: u64,
}

impl Workspace {
    pub fn new(documents: Vec<DocumentState>, panes: [PaneState; 2]) -> Self {
        let next_document_id = documents
            .iter()
            .map(|d| d.id)
            .max()
            .unwrap_or(0)
            .wrapping_add(1)
            .max(1);
        Self {
            documents,
            panes,
            active_pane: PaneId::Primary,
            next_document_id,
            mode: WorkspaceMode::Single,
            outline_cache: OutlineCache::default(),
            diff_version: 0,
        }
    }

    // ---- mode transitions (single writers of `mode`) ----

    pub fn is_split(&self) -> bool {
        matches!(self.mode, WorkspaceMode::Split { .. })
    }

    pub fn is_outline_open(&self) -> bool {
        matches!(self.mode, WorkspaceMode::Outline { .. })
    }

    pub fn outline_focused(&self) -> bool {
        matches!(self.mode, WorkspaceMode::Outline { focused: true })
    }

    /// Carries the live diff cache version (plus the clear bump the
    /// old flag-based `clear_split_diff_state` applied) into
    /// `diff_version` before the state is dropped.
    fn stash_diff_version(&mut self) {
        if let WorkspaceMode::Split { diff: Some(state) } = &self.mode {
            self.diff_version = state.cache.version.wrapping_add(1);
        }
    }

    /// Enters split screen with diff off (any live diff version is
    /// stashed first); the outline cache is untouched.
    pub(super) fn enter_split(&mut self) {
        self.stash_diff_version();
        self.mode = WorkspaceMode::Split { diff: None };
    }

    /// Exits split screen back to single-pane mode, preserving the
    /// diff version counter.
    pub(super) fn exit_split(&mut self) {
        self.stash_diff_version();
        self.mode = WorkspaceMode::Single;
    }

    /// Enters outline mode with the given keyboard focus. The
    /// heading cache in `outline_cache` is untouched.
    pub(super) fn enter_outline(&mut self, focused: bool) {
        self.stash_diff_version();
        self.mode = WorkspaceMode::Outline { focused };
    }

    /// Closes the outline back to single-pane mode. The heading
    /// cache stays on the workspace for a zero-recompute reopen.
    pub(super) fn exit_outline(&mut self) {
        if self.is_outline_open() {
            self.mode = WorkspaceMode::Single;
        }
    }

    /// Moves outline keyboard focus (no-op outside outline mode).
    pub(super) fn set_outline_focused(&mut self, focused: bool) {
        if self.is_outline_open() {
            self.mode = WorkspaceMode::Outline { focused };
        }
    }

    /// Enables split-diff (no-op unless in split with diff off),
    /// seeding the cache version from the preserved counter.
    pub(super) fn enable_split_diff(&mut self) {
        if matches!(self.mode, WorkspaceMode::Split { diff: None }) {
            self.mode = WorkspaceMode::Split {
                diff: Some(SplitDiffState {
                    cache: DiffCache {
                        key: None,
                        hunks: Vec::new(),
                        inline_cache: Box::new(InlineDiffCache::default()),
                        version: self.diff_version,
                    },
                    current_hunk: None,
                }),
            };
        }
    }

    /// Disables split-diff, preserving the version counter.
    pub(super) fn disable_split_diff(&mut self) {
        self.clear_split_diff_state();
    }

    /// Clears split-diff state (used when a pane reassignment breaks
    /// the split-diff invariant: split off or same document twice).
    pub(super) fn clear_split_diff_state(&mut self) {
        self.stash_diff_version();
        if matches!(self.mode, WorkspaceMode::Split { diff: Some(_) }) {
            self.mode = WorkspaceMode::Split { diff: None };
        }
    }

    pub fn split_diff_state(&self) -> Option<&SplitDiffState> {
        match &self.mode {
            WorkspaceMode::Split { diff } => diff.as_ref(),
            _ => None,
        }
    }

    pub fn split_diff_state_mut(&mut self) -> Option<&mut SplitDiffState> {
        match &mut self.mode {
            WorkspaceMode::Split { diff } => diff.as_mut(),
            _ => None,
        }
    }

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
        self.is_split()
    }

    /// Phase 4B: whether the outline panel is open.
    pub fn outline_open(&self) -> bool {
        self.is_outline_open()
    }

    /// Phase 4B: cached outline entries of the primary document.
    pub fn outline_entries(&self) -> &[crate::writer::OutlineEntry] {
        &self.outline_cache.entries
    }

    /// Phase 4B: absolute index of the selected outline entry.
    pub fn outline_selected_index(&self) -> usize {
        self.outline_cache.selected
    }

    /// Phase 4B: absolute entry index at the top of the shown page.
    pub fn outline_page_start(&self) -> usize {
        self.outline_cache.page_start
    }

    pub(super) fn document_index(&self, document_id: DocumentId) -> Option<usize> {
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
        self.active_document().is_dirty()
    }

    pub(super) fn set_active_doc_dirty(&mut self, dirty: bool, now: Instant) {
        let document_id = self.active_document_id();
        self.set_document_dirty(document_id, dirty, now);
    }

    pub(super) fn set_document_dirty(
        &mut self,
        document_id: DocumentId,
        dirty: bool,
        now: Instant,
    ) {
        if let Some(doc) = self.document_mut(document_id) {
            if dirty {
                // `last_edit_at` tracks the most recent edit (large-file
                // idle autosave), while `dirty_since` keeps the start of
                // the quiet period and is only set once.
                doc.mark_dirty(now);
            } else {
                doc.clear_dirty_timers();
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
        self.active_document().is_read_only()
    }

    pub fn any_document_dirty(&self) -> bool {
        self.documents
            .iter()
            .any(|d| d.is_dirty() && !d.is_read_only())
    }

    pub(super) fn allocate_document_id(&mut self) -> DocumentId {
        let id = self.next_document_id;
        self.next_document_id = self.next_document_id.wrapping_add(1).max(1);
        id
    }

    /// Registers a fresh clean document built from an already-streamed
    /// tree: no full-text `String` is materialized on the way in, and
    /// the document starts exactly at its persisted save point.
    pub(super) fn add_clean_document_from_tree(
        &mut self,
        draft_id: String,
        tree: ParagraphTree,
        read_only: bool,
    ) -> DocumentId {
        let id = self.allocate_document_id();
        let mut buffer = WriterDocumentBuffer::from_tree(tree);
        buffer.mark_save_point();
        self.documents
            .push(DocumentState::open_clean(id, draft_id, buffer, read_only));
        id
    }

    /// [`Self::add_clean_document_from_tree`] for a brand-new empty
    /// draft.
    pub(super) fn add_clean_empty_document(&mut self, draft_id: String) -> DocumentId {
        self.add_clean_document_from_tree(draft_id, ParagraphTree::from_str(""), false)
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
        if !self.is_split() || !distinct {
            self.clear_split_diff_state();
        }
    }

    /// Removes documents no pane references (post-flush cleanup after a
    /// pane switched documents or split mode was turned off). In single
    /// mode only the active pane's document survives: the hidden
    /// Secondary pane is rebound to it so it can never pin (or later
    /// resurrect) the boot draft after a switch/new/recovery.
    pub(super) fn close_unreferenced_documents(&mut self) {
        if !self.is_split() {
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
            match self.documents[doc_idx].buffer.edits_since(seen_version) {
                Ok(edits) => {
                    // Translate through each edit in version order so
                    // edits at both ends of the file cannot merge into
                    // one bounding box that clamps a mid-file cursor
                    // back to the start; snap once against the new
                    // buffer at the end.
                    for edit in edits {
                        cursor = translate_position_through_edit(cursor, edit);
                        anchor = anchor.map(|a| translate_position_through_edit(a, edit));
                    }
                    cursor = self.documents[doc_idx]
                        .buffer
                        .snap_position_to_cluster_boundary(cursor.min(len));
                    anchor = anchor.map(|a| {
                        self.documents[doc_idx]
                            .buffer
                            .snap_position_to_cluster_boundary(a.min(len))
                    });
                }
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
}

impl super::WriterApp {
    pub fn pane(&self, pane_id: PaneId) -> &PaneState {
        self.workspace.pane(pane_id)
    }

    pub fn pane_mut(&mut self, pane_id: PaneId) -> &mut PaneState {
        self.workspace.pane_mut(pane_id)
    }

    pub fn active_pane(&self) -> &PaneState {
        self.workspace.active_pane()
    }

    pub fn active_pane_mut(&mut self) -> &mut PaneState {
        self.workspace.active_pane_mut()
    }

    pub fn active_pane_id(&self) -> PaneId {
        self.workspace.active_pane_id()
    }

    pub fn is_split_enabled(&self) -> bool {
        self.workspace.is_split_enabled()
    }

    /// Phase 4B: whether the outline panel is open.
    pub fn outline_open(&self) -> bool {
        self.workspace.outline_open()
    }

    /// Phase 4B: whether keyboard focus is in the outline list.
    pub fn outline_focused(&self) -> bool {
        self.workspace.outline_focused()
    }

    /// Phase 4B: cached outline entries of the primary document.
    pub fn outline_entries(&self) -> &[crate::writer::OutlineEntry] {
        self.workspace.outline_entries()
    }

    /// Phase 4B: absolute index of the selected outline entry.
    pub fn outline_selected_index(&self) -> usize {
        self.workspace.outline_selected_index()
    }

    /// Phase 4B: absolute entry index at the top of the shown page.
    pub fn outline_page_start(&self) -> usize {
        self.workspace.outline_page_start()
    }

    pub fn document(&self, document_id: DocumentId) -> Option<&DocumentState> {
        self.workspace.document(document_id)
    }

    pub fn document_mut(&mut self, document_id: DocumentId) -> Option<&mut DocumentState> {
        self.workspace.document_mut(document_id)
    }

    pub fn document_by_draft_id(&self, draft_id: &str) -> Option<&DocumentState> {
        self.workspace.document_by_draft_id(draft_id)
    }

    pub fn active_document_id(&self) -> DocumentId {
        self.workspace.active_document_id()
    }

    pub fn active_document(&self) -> &DocumentState {
        self.workspace.active_document()
    }

    pub fn active_document_mut(&mut self) -> &mut DocumentState {
        self.workspace.active_document_mut()
    }

    pub fn primary_document(&self) -> &DocumentState {
        self.workspace.primary_document()
    }

    pub fn doc_buffer(&self) -> &crate::writer::WriterDocumentBuffer {
        self.workspace.doc_buffer()
    }

    pub fn doc_buffer_mut(&mut self) -> &mut crate::writer::WriterDocumentBuffer {
        self.workspace.doc_buffer_mut()
    }

    pub fn current_draft_id(&self) -> &str {
        self.workspace.current_draft_id()
    }

    pub fn doc_dirty(&self) -> bool {
        self.workspace.doc_dirty()
    }

    pub fn set_active_doc_dirty(&mut self, dirty: bool) {
        let now = self.now();
        self.workspace.set_active_doc_dirty(dirty, now);
    }

    pub(super) fn set_document_dirty(&mut self, document_id: DocumentId, dirty: bool) {
        let now = self.now();
        self.workspace.set_document_dirty(document_id, dirty, now);
    }

    pub fn viewport(&self) -> &WriterViewport {
        self.workspace.viewport()
    }

    pub fn viewport_mut(&mut self) -> &mut WriterViewport {
        self.workspace.viewport_mut()
    }

    pub fn layout_cache(&self) -> &crate::writer::PaneLayoutCache {
        self.workspace.layout_cache()
    }

    pub fn layout_cache_mut(&mut self) -> &mut crate::writer::PaneLayoutCache {
        self.workspace.layout_cache_mut()
    }

    pub fn phantom_gap(&self) -> Option<&crate::writer::PhantomDeletionGap> {
        self.workspace.phantom_gap()
    }

    pub fn active_document_read_only(&self) -> bool {
        self.workspace.active_document_read_only()
    }

    pub fn any_document_dirty(&self) -> bool {
        self.workspace.any_document_dirty()
    }
}

impl super::WriterApp {
    pub(super) fn update_last_draft_config(&mut self) {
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
        self.workspace.assign_document_to_pane(pane_id, document_id);
        self.workspace.close_unreferenced_documents();
        if pane_id == self.workspace.active_pane {
            self.viewport_mut().reset_to_cursor();
        }
        self.update_last_draft_config();
        true
    }

    /// Anti-split-brain open: returns the existing `DocumentId` when the
    /// draft is already open in any pane, otherwise loads it from disk and
    /// registers a new document. An already-open document is reused
    /// as-is: the `read_only` request must never silently lock a writable
    /// document the user may already be editing; the flag only
    /// applies to freshly loaded documents.
    pub(super) fn load_or_open_document(
        &mut self,
        draft_id: &str,
        read_only: bool,
    ) -> Option<DocumentId> {
        if let Some(existing) = self.document_by_draft_id(draft_id) {
            return Some(existing.id);
        }
        let rec = self.drafts.load_draft_tree(draft_id)?;
        Some(
            self.workspace
                .add_clean_document_from_tree(rec.summary.id, rec.tree, read_only),
        )
    }

    /// Phase 4A focus switch: commits IME composition, clears the phantom
    /// gap, saves the leaving pane's cursor/selection, then restores the
    /// entering pane's (translated through any intervening edits).
    pub fn switch_active_pane(&mut self, target: PaneId) -> RefreshMode {
        if !self.workspace.is_split() || target == self.workspace.active_pane {
            return RefreshMode::None;
        }
        let _ = self.commit_ime_into_active_document();
        self.clear_phantom_gap();
        self.workspace
            .save_pane_cursor_from_buffer(self.workspace.active_pane);
        self.last_candidate_bar = None;
        self.workspace.active_pane = target;
        self.workspace.restore_pane_cursor_to_buffer(target);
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
            !doc.is_read_only()
                && ((doc.is_dirty() && !doc.is_saved_state()) || doc.has_uncompacted_wal())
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
        if !self.workspace.is_split() {
            let _ = self.commit_ime_into_active_document();
            self.clear_phantom_gap();
            self.workspace.sync_active_pane_from_buffer();
            // Safety: a distinct dirty document lingering in the hidden
            // secondary pane (should not occur in single mode) must be
            // flushed before it is dropped below.
            let primary_doc = self.pane(PaneId::Primary).document_id;
            if !self.flush_dirty_secondary_if_distinct() {
                return RefreshMode::QualityGc16;
            }
            // Phase 4B mutual exclusion: enabling split closes the
            // outline (the primary document is unchanged).
            self.workspace.enter_split();
            self.workspace.active_pane = PaneId::Primary;
            // Always open same-draft dual view on the Primary pane's
            // current document: the fresh secondary view
            // starts at the shared buffer cursor with a reset viewport,
            // layout cache and draw stamp (via `reset_to_document`).
            self.workspace
                .assign_document_to_pane(PaneId::Secondary, primary_doc);
            self.workspace.close_unreferenced_documents();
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
        if !self.workspace.is_split() {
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
        self.workspace
            .save_pane_cursor_from_buffer(self.workspace.active_pane);
        self.workspace.active_pane = PaneId::Primary;
        self.workspace
            .restore_pane_cursor_to_buffer(PaneId::Primary);
        self.workspace.exit_split();
        if distinct_secondary {
            self.workspace
                .assign_document_to_pane(PaneId::Secondary, primary_doc);
        }
        self.workspace.close_unreferenced_documents();
        true
    }

    pub(super) fn create_and_switch_new_draft(&mut self) -> bool {
        self.clear_phantom_gap();
        let Some(flush) = self.flush_before_transition("CreateNewDraft") else {
            return false;
        };
        match self.drafts.create_new_draft() {
            Ok(rec) => {
                let new_id = rec.summary.id.clone();
                let document_id = self.workspace.add_clean_empty_document(new_id.clone());
                let active = self.workspace.active_pane;
                self.workspace.assign_document_to_pane(active, document_id);
                self.workspace.close_unreferenced_documents();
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
                self.active_document_mut()
                    .set_save_error_notice(msg.clone());
                self.set_notice(msg);
                false
            }
        }
    }
}
