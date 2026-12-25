//! Document-level state owned by a [`super::Workspace`].
//!
//! `DocumentState` owns everything tied to one manuscript file (buffer,
//! draft id, dirty flag + quiet-period start, persisted-state marker,
//! save-error notice, read-only flag, and WAL placement metadata).

use crate::writer::wal::{WAL_DATA_OFFSET, WAL_MIN_FILE_BYTES};
use crate::writer::{DocHash, DocumentSnapshot, WriterDocumentBuffer};
use std::time::Instant;

/// Stable identity of an open document within a workspace session.
pub type DocumentId = u64;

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

    pub(in crate::app) fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    pub(in crate::app) fn record_saved_state(
        &mut self,
        doc_generation: u64,
        content_state_id: u64,
    ) {
        self.last_saved_state = (doc_generation, content_state_id);
    }

    pub(in crate::app) fn base_disk_fingerprint(&self) -> Option<(u64, DocHash)> {
        self.base_disk_fingerprint
    }

    pub(in crate::app) fn last_persisted_snapshot(&self) -> Option<&DocumentSnapshot> {
        self.last_persisted_snapshot.as_ref()
    }

    pub(in crate::app) fn wal_epoch(&self) -> u64 {
        self.wal_epoch
    }

    pub(in crate::app) fn wal_lsn(&self) -> u64 {
        self.wal_lsn
    }

    pub(in crate::app) fn wal_write_offset(&self) -> u64 {
        self.wal_write_offset
    }

    pub(in crate::app) fn wal_slab_capacity(&self) -> u64 {
        self.wal_slab_capacity
    }

    #[cfg(test)]
    pub(in crate::app) fn set_dirty_since_for_test(&mut self, since: Option<Instant>) {
        self.dirty_since = since;
    }

    #[cfg(test)]
    pub(in crate::app) fn clear_wal_base_for_test(&mut self) {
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
