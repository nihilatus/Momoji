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

use crate::render::RectF;
use crate::ui::WriterViewport;
use crate::writer::wal::{WAL_DATA_OFFSET, WAL_MIN_FILE_BYTES};
use crate::writer::{
    DiffHunk, DocHash, DocumentSnapshot, OutlineEntry, PaneLayoutCache, PhantomDeletionGap,
    WriterDocumentBuffer,
};
use std::time::Instant;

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
    pub dirty: bool,
    pub read_only: bool,
    pub save_error_notice: Option<String>,
    /// Start of this document's 30-second silent-flush quiet period.
    pub dirty_since: Option<Instant>,
    /// Most recent edit moment while dirty (large-document autosave
    /// idle trigger). Initialized from `dirty_since` in
    /// [`DocumentState::new`] and refreshed on every dirty marking.
    pub last_edit_at: Option<Instant>,
    /// `(doc_generation, content_state_id)` of the last persisted state;
    /// `(0, 0)` means nothing was ever persisted for this buffer.
    pub(crate) last_saved_state: (u64, u64),
    /// Snapshot of the last content known to be durably persisted
    /// (main file after compaction, or main+WAL after an append).
    /// `None` until the document has a clean on-disk base.
    pub(crate) last_persisted_snapshot: Option<DocumentSnapshot>,
    /// `(byte_len, DocHash)` of the compacted main file (the WAL base
    /// fingerprint). `None` until a clean on-disk base exists.
    pub(crate) base_disk_fingerprint: Option<(u64, DocHash)>,
    /// Active slab epoch (0 = no slab on disk yet, >= 1 = pre-allocated slab).
    pub(crate) wal_epoch: u64,
    /// Frames written in the current epoch (0 = no uncompacted frame).
    pub(crate) wal_lsn: u64,
    /// Next frame write offset within the current slab.
    pub(crate) wal_write_offset: u64,
    /// Pre-allocated slab capacity (0 = no slab yet).
    pub(crate) wal_slab_capacity: u64,
}

impl DocumentState {
    pub fn new(
        id: DocumentId,
        draft_id: String,
        buffer: WriterDocumentBuffer,
        dirty: bool,
        read_only: bool,
        save_error_notice: Option<String>,
        dirty_since: Option<Instant>,
    ) -> Self {
        let last_saved_state = if dirty {
            (0, 0)
        } else {
            (buffer.doc_generation(), buffer.content_state_id())
        };
        let last_persisted_snapshot = if dirty { None } else { Some(buffer.snapshot()) };
        let base_disk_fingerprint = if dirty {
            None
        } else {
            Some((
                u64::try_from(buffer.byte_len()).unwrap_or(u64::MAX),
                buffer.paragraph_tree().doc_hash(),
            ))
        };
        Self {
            id,
            draft_id,
            buffer,
            dirty,
            read_only,
            save_error_notice,
            last_edit_at: dirty_since,
            dirty_since,
            last_saved_state,
            last_persisted_snapshot,
            base_disk_fingerprint,
            wal_epoch: 0,
            wal_lsn: 0,
            wal_write_offset: WAL_DATA_OFFSET,
            wal_slab_capacity: 0,
        }
    }

    /// O(1) "current content == last persisted content" check.
    pub fn is_saved_state(&self) -> bool {
        self.buffer.doc_generation() == self.last_saved_state.0
            && self.buffer.content_state_id() == self.last_saved_state.1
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
        if self.is_saved_state() {
            self.dirty = false;
            self.dirty_since = None;
            self.last_edit_at = None;
            true
        } else {
            false
        }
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
/// rendered* body pixels (Phase 4A review P0-1). The inactive pane may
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

/// Phase 4B outline-mode state: visibility, keyboard focus (outline
/// list vs. the primary editor), the cached heading list, and the
/// list selection / paging.
///
/// The cached `entries` are keyed by
/// `(DocumentId, doc_generation, edit_version)` in `cache_key`;
/// scrolling or refocusing never recomputes them.
#[derive(Debug, Default)]
pub struct OutlineState {
    pub open: bool,
    /// True when keyboard focus is in the outline list (meaningful
    /// only while `open`); false means focus is in the primary editor.
    pub focused: bool,
    pub entries: Vec<OutlineEntry>,
    /// `(DocumentId, doc_generation, edit_version)` the cache was
    /// built for; `None` means never built.
    pub cache_key: Option<(DocumentId, u64, u64)>,
    /// Absolute index into `entries` of the selected heading.
    pub selected: usize,
    /// Absolute entry index at the top of the currently shown page.
    pub page_start: usize,
}

impl OutlineState {
    pub fn new() -> Self {
        Self::default()
    }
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
        self.version = self.version.wrapping_add(1);
    }
}
