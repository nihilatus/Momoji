//! Pane, outline cache, split-diff cache, and workspace mode types.

use super::DocumentId;
use crate::kernel::RectF;
use crate::writer::{
    DiffHunk, InlineDiffCache, OutlineEntry, PaneLayoutCache, ParagraphTree, PhantomDeletionGap,
    WriterDocumentBuffer, WriterViewport,
};
use std::time::Instant;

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

/// One editor window (Primary or Secondary) onto a [`super::DocumentState`].
pub struct PaneState {
    document_id: DocumentId,
    /// This pane's independent cursor (byte offset, grapheme-snapped).
    cursor: usize,
    selection_anchor: Option<usize>,
    viewport: WriterViewport,
    layout_cache: PaneLayoutCache,
    phantom_gap: Option<PhantomDeletionGap>,
    phantom_deadline: Option<Instant>,
    /// Document generation/edit version this pane's cursor was last
    /// synchronized against; edits past this point are translated through
    /// `BufferEdit` on the next sync.
    seen_generation: u64,
    seen_edit_version: u64,
    /// Set when layout refinement changed this pane's displayed page since
    /// its last render; forces a redraw of this pane in split mode.
    layout_refinement_dirty: bool,
    /// Stamp of this pane's last actually-rendered split body (see
    /// [`PaneDrawStamp`]); `None` until the pane is rendered in split mode.
    last_drawn_stamp: Option<PaneDrawStamp>,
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

    pub fn document_id(&self) -> DocumentId {
        self.document_id
    }

    pub(super) fn set_document_id(&mut self, document_id: DocumentId) {
        self.document_id = document_id;
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection_anchor(&self) -> Option<usize> {
        self.selection_anchor
    }

    pub(in crate::app) fn seen_version(&self) -> (u64, u64) {
        (self.seen_generation, self.seen_edit_version)
    }

    pub(in crate::app) fn sync_cursor_state(
        &mut self,
        cursor: usize,
        selection_anchor: Option<usize>,
        seen_generation: u64,
        seen_edit_version: u64,
    ) {
        self.cursor = cursor;
        self.selection_anchor = selection_anchor;
        self.seen_generation = seen_generation;
        self.seen_edit_version = seen_edit_version;
    }

    pub(in crate::app) fn reset_layout_for_projection(
        &mut self,
        cursor: usize,
        selection_anchor: Option<usize>,
    ) {
        self.cursor = cursor;
        self.selection_anchor = selection_anchor;
        self.layout_cache = PaneLayoutCache::new();
        self.viewport = WriterViewport::default();
        self.last_drawn_stamp = None;
    }

    pub fn viewport(&self) -> &WriterViewport {
        &self.viewport
    }

    pub(in crate::app) fn viewport_mut(&mut self) -> &mut WriterViewport {
        &mut self.viewport
    }

    pub fn layout_cache(&self) -> &PaneLayoutCache {
        &self.layout_cache
    }

    pub(in crate::app) fn layout_cache_mut(&mut self) -> &mut PaneLayoutCache {
        &mut self.layout_cache
    }

    pub(in crate::app) fn viewport_and_cache_mut(
        &mut self,
    ) -> (&mut WriterViewport, &mut PaneLayoutCache) {
        (&mut self.viewport, &mut self.layout_cache)
    }

    pub fn phantom_gap(&self) -> Option<&PhantomDeletionGap> {
        self.phantom_gap.as_ref()
    }

    pub fn phantom_deadline(&self) -> Option<Instant> {
        self.phantom_deadline
    }

    pub(in crate::app) fn apply_phantom_delete(
        &mut self,
        anchor_byte: usize,
        deleted: &str,
        forward: bool,
        deadline: Instant,
    ) {
        match self.phantom_gap.as_mut() {
            Some(existing)
                if !forward
                    && anchor_byte.checked_add(deleted.len()) == Some(existing.anchor_byte) =>
            {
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
        self.phantom_deadline = Some(deadline);
    }

    pub fn clear_phantom(&mut self) {
        self.phantom_gap = None;
        self.phantom_deadline = None;
    }

    pub fn layout_refinement_dirty(&self) -> bool {
        self.layout_refinement_dirty
    }

    pub(in crate::app) fn set_layout_refinement_dirty(&mut self, dirty: bool) {
        self.layout_refinement_dirty = dirty;
    }

    pub fn last_drawn_stamp(&self) -> Option<PaneDrawStamp> {
        self.last_drawn_stamp
    }

    pub(in crate::app) fn set_last_drawn_stamp(&mut self, stamp: Option<PaneDrawStamp>) {
        self.last_drawn_stamp = stamp;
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

/// Disjoint borrow of split-diff inputs for one pane so `app/display/frame_prep.rs`
/// can compute Tier-2 inline marks through `&mut InlineDiffCache` without cloning
/// hunks or paragraph trees.
pub(in crate::app) struct SplitDiffPrepParts<'a> {
    pub hunks: &'a [DiffHunk],
    pub from_left: bool,
    pub this_buf: &'a WriterDocumentBuffer,
    pub other_tree: &'a ParagraphTree,
    pub cache: &'a PaneLayoutCache,
    pub inline_cache: &'a mut InlineDiffCache,
}
