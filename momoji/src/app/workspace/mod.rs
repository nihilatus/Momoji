//! Phase 4A multi-document / dual-pane workspace state.
//!
//! Anti-split-brain invariant: panes reference documents by
//! [`DocumentId`]; two panes opened on the same `draft_id` always resolve
//! to the same `DocumentId` and therefore share one buffer instance.
//! Same-document panes keep independent cursors: the shared buffer's
//! cursor/selection always mirrors the *active* pane, while the inactive
//! pane's cursor is translated through `BufferEdit`s (see `sync.rs`).
//!
//! All collection/pane/mode fields on [`Workspace`] are private so no
//! sibling module can bypass the anti-split-brain invariant by mutating
//! raw `Vec<DocumentState>` or pane bindings directly.

mod coordinator;
mod document;
mod pane;
mod sync;

pub use document::{DocumentId, DocumentState};
pub(in crate::app) use pane::SplitDiffPrepParts;
pub use pane::{
    DiffCache, OutlineCache, PaneDrawStamp, PaneId, PaneState, SplitDiffState, WorkspaceMode,
};

use crate::writer::{
    DiffHunk, InlineDiffCache, OutlineEntry, PaneLayoutCache, ParagraphTree, PhantomDeletionGap,
    TypesetProfile, WriterDocumentBuffer, WriterViewport, TYPESET_PROFILE_JA,
};
use std::time::Instant;

/// Pure in-memory workspace: open documents, the two panes, pane
/// focus, and the mutually-exclusive editor modes (single / outline /
/// split±diff). Holds no I/O handles (`DraftRepository`, IME, Bluetooth,
/// hardware); cross-module coordination (flush-before-transition, IME
/// commit, ...) stays in `coordinator.rs` on `WriterApp`.
pub struct Workspace {
    documents: Vec<DocumentState>,
    /// [Primary, Secondary] window states.
    panes: [PaneState; 2],
    active_pane: PaneId,
    next_document_id: DocumentId,
    /// Default typesetting profile applied to newly created/opened documents.
    typeset_profile: TypesetProfile,
    /// Mutually-exclusive editor mode (single / outline / split±diff).
    mode: WorkspaceMode,
    /// Outline heading cache; survives mode transitions (see
    /// [`OutlineCache`]).
    outline_cache: OutlineCache,
    /// Monotonic `DiffCache::version` preservation: when a
    /// `SplitDiffState` is dropped, its (clear-bumped) version lands
    /// here so the next split-diff session continues the sequence
    /// instead of restarting at 0.
    diff_version: u64,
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
            typeset_profile: TYPESET_PROFILE_JA,
            mode: WorkspaceMode::Single,
            outline_cache: OutlineCache::default(),
            diff_version: 0,
        }
    }

    // ---- mode transitions (single writers of `mode`) ----

    pub fn mode(&self) -> &WorkspaceMode {
        &self.mode
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub fn is_split(&self) -> bool {
        match self.mode {
            WorkspaceMode::Split { .. } => true,
            WorkspaceMode::Single | WorkspaceMode::Outline { .. } => false,
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub fn is_outline_open(&self) -> bool {
        match self.mode {
            WorkspaceMode::Outline { .. } => true,
            WorkspaceMode::Single | WorkspaceMode::Split { .. } => false,
        }
    }

    #[deny(clippy::wildcard_enum_match_arm)]
    pub fn outline_focused(&self) -> bool {
        match self.mode {
            WorkspaceMode::Outline { focused } => focused,
            WorkspaceMode::Single | WorkspaceMode::Split { .. } => false,
        }
    }

    /// True only in the fully-active split-diff configuration: split on,
    /// both panes open, distinct documents, diff toggled on.
    pub(in crate::app) fn is_split_diff_active(&self) -> bool {
        self.split_diff_state().is_some()
            && self.panes[PaneId::Primary.index()].document_id()
                != self.panes[PaneId::Secondary.index()].document_id()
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
    pub(in crate::app) fn enter_split(&mut self) {
        self.stash_diff_version();
        self.mode = WorkspaceMode::Split { diff: None };
    }

    /// Exits split screen back to single-pane mode, preserving the
    /// diff version counter.
    pub(in crate::app) fn exit_split(&mut self) {
        self.stash_diff_version();
        self.mode = WorkspaceMode::Single;
    }

    /// Enters outline mode with the given keyboard focus. The
    /// heading cache in `outline_cache` is untouched.
    pub(in crate::app) fn enter_outline(&mut self, focused: bool) {
        self.stash_diff_version();
        self.mode = WorkspaceMode::Outline { focused };
    }

    /// Closes the outline back to single-pane mode. The heading
    /// cache stays on the workspace for a zero-recompute reopen.
    pub(in crate::app) fn exit_outline(&mut self) {
        if self.is_outline_open() {
            self.mode = WorkspaceMode::Single;
        }
    }

    /// Moves outline keyboard focus (no-op outside outline mode).
    pub(in crate::app) fn set_outline_focused(&mut self, focused: bool) {
        if self.is_outline_open() {
            self.mode = WorkspaceMode::Outline { focused };
        }
    }

    /// Enables split-diff (no-op unless in split with diff off),
    /// seeding the cache version from the preserved counter.
    pub(in crate::app) fn enable_split_diff(&mut self) {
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
    pub(in crate::app) fn disable_split_diff(&mut self) {
        self.clear_split_diff_state();
    }

    /// Clears split-diff state (used when a pane reassignment breaks
    /// the split-diff invariant: split off or same document twice).
    pub(in crate::app) fn clear_split_diff_state(&mut self) {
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

    /// Borrows hunks/buffers/layout cache immutably and `inline_cache` mutably
    /// across disjoint `Workspace` fields so frame prep can compute Tier-2
    /// inline marks before calling the read-only `ui/` layer.
    pub(in crate::app) fn split_diff_prep_parts_mut(
        &mut self,
        pane_id: PaneId,
    ) -> Option<SplitDiffPrepParts<'_>> {
        let state = match &mut self.mode {
            WorkspaceMode::Split { diff: Some(state) } => state,
            _ => return None,
        };
        let this_pane = &self.panes[pane_id.index()];
        let other_pane = &self.panes[pane_id.other().index()];
        let from_left = pane_id == PaneId::Secondary;
        let this_doc = self
            .documents
            .iter()
            .find(|d| d.id == this_pane.document_id())?;
        let other_doc = self
            .documents
            .iter()
            .find(|d| d.id == other_pane.document_id())?;
        Some(SplitDiffPrepParts {
            hunks: &state.cache.hunks,
            from_left,
            this_buf: &this_doc.buffer,
            other_tree: other_doc.buffer.paragraph_tree(),
            cache: this_pane.layout_cache(),
            inline_cache: &mut state.cache.inline_cache,
        })
    }

    /// Updates the split-diff cache in place and records the bumped
    /// monotonic version on the workspace. Returns `None` if diff mode
    /// is inactive.
    pub(in crate::app) fn update_split_diff_cache(
        &mut self,
        key: (DocumentId, u64, u64, DocumentId, u64, u64),
        hunks: Vec<DiffHunk>,
    ) -> Option<u64> {
        let version = {
            let state = self.split_diff_state_mut()?;
            state.cache.key = Some(key);
            state.cache.hunks = hunks;
            state.cache.version = state.cache.version.wrapping_add(1);
            state.current_hunk = None;
            state.cache.version
        };
        self.diff_version = version;
        Some(version)
    }

    // ---- pane accessors ----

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

    /// Borrows `pane_id` mutably and its bound document immutably in a
    /// single disjoint borrow so callers can drive layout/viewport ops
    /// without cloning buffers or exposing raw slices.
    pub(in crate::app) fn pane_and_doc_mut(
        &mut self,
        pane_id: PaneId,
    ) -> Option<(&mut PaneState, &DocumentState)> {
        let pane_idx = pane_id.index();
        let doc_id = self.panes[pane_idx].document_id();
        let doc_idx = self.documents.iter().position(|d| d.id == doc_id)?;
        Some((&mut self.panes[pane_idx], &self.documents[doc_idx]))
    }

    /// Active-pane counterpart to [`Self::pane_and_doc_mut`].
    pub(in crate::app) fn active_pane_and_doc_mut(&mut self) -> (&mut PaneState, &DocumentState) {
        let id = self.active_pane;
        self.pane_and_doc_mut(id)
            .expect("active pane document must be open")
    }

    pub(in crate::app) fn clear_all_draw_stamps(&mut self) {
        for pane in &mut self.panes {
            pane.set_last_drawn_stamp(None);
        }
    }

    pub(in crate::app) fn has_unmeasured_layout(&self) -> bool {
        if self.is_split() {
            self.panes[PaneId::Primary.index()]
                .layout_cache()
                .has_unmeasured()
                || self.panes[PaneId::Secondary.index()]
                    .layout_cache()
                    .has_unmeasured()
        } else {
            self.active_pane().layout_cache().has_unmeasured()
        }
    }

    pub fn is_split_enabled(&self) -> bool {
        self.is_split()
    }

    // ---- outline cache accessors ----

    pub(in crate::app) fn outline_cache(&self) -> &OutlineCache {
        &self.outline_cache
    }

    pub(in crate::app) fn outline_cache_mut(&mut self) -> &mut OutlineCache {
        &mut self.outline_cache
    }

    /// Phase 4B: whether the outline panel is open.
    pub fn outline_open(&self) -> bool {
        self.is_outline_open()
    }

    /// Phase 4B: cached outline entries of the primary document.
    pub fn outline_entries(&self) -> &[OutlineEntry] {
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

    // ---- document accessors & invariant-preserving lifecycle ----

    pub fn documents(&self) -> &[DocumentState] {
        &self.documents
    }

    pub(in crate::app) fn document_ids(&self) -> Vec<DocumentId> {
        self.documents.iter().map(|d| d.id).collect()
    }

    pub(in crate::app) fn document_index(&self, document_id: DocumentId) -> Option<usize> {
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

    pub(in crate::app) fn document_id_by_draft_id(&self, draft_id: &str) -> Option<DocumentId> {
        self.document_by_draft_id(draft_id).map(|d| d.id)
    }

    pub fn active_document_id(&self) -> DocumentId {
        self.active_pane().document_id()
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
        let id = self.pane(PaneId::Primary).document_id();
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

    pub(in crate::app) fn set_active_doc_dirty(&mut self, dirty: bool, now: Instant) {
        let document_id = self.active_document_id();
        self.set_document_dirty(document_id, dirty, now);
    }

    pub(in crate::app) fn set_document_dirty(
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
        self.active_pane().viewport()
    }

    pub fn viewport_mut(&mut self) -> &mut WriterViewport {
        self.active_pane_mut().viewport_mut()
    }

    pub fn layout_cache(&self) -> &PaneLayoutCache {
        self.active_pane().layout_cache()
    }

    pub fn layout_cache_mut(&mut self) -> &mut PaneLayoutCache {
        self.active_pane_mut().layout_cache_mut()
    }

    pub fn phantom_gap(&self) -> Option<&PhantomDeletionGap> {
        self.active_pane().phantom_gap()
    }

    pub fn active_document_read_only(&self) -> bool {
        self.active_document().is_read_only()
    }

    pub fn any_document_dirty(&self) -> bool {
        self.documents
            .iter()
            .any(|d| d.is_dirty() && !d.is_read_only())
    }

    pub(in crate::app) fn first_save_error_notice(&self) -> Option<&str> {
        if let Some(notice) = self.active_document().save_error_notice() {
            return Some(notice);
        }
        self.documents
            .iter()
            .find_map(|doc| doc.save_error_notice())
    }

    pub(in crate::app) fn has_any_save_error(&self) -> bool {
        self.documents
            .iter()
            .any(|doc| doc.save_error_notice().is_some())
    }

    pub(in crate::app) fn save_error_snapshot(&self) -> Vec<Option<String>> {
        self.documents
            .iter()
            .map(|d| d.save_error_notice().map(str::to_string))
            .collect()
    }

    pub(in crate::app) fn clear_saved_dirty_documents(&mut self) -> bool {
        let mut cleared = false;
        for doc in &mut self.documents {
            if doc.is_dirty() && !doc.is_read_only() && doc.clear_dirty_if_saved() {
                cleared = true;
            }
        }
        cleared
    }

    pub(in crate::app) fn clear_clean_document_timers(&mut self) {
        for doc in &mut self.documents {
            if !doc.is_dirty() {
                doc.clear_dirty_timers();
            }
        }
    }

    #[cfg(test)]
    pub(in crate::app) fn set_all_dirty_since_for_test(&mut self, since: Option<Instant>) {
        for doc in &mut self.documents {
            doc.set_dirty_since_for_test(since);
        }
    }

    fn allocate_document_id(&mut self) -> DocumentId {
        let id = self.next_document_id;
        self.next_document_id = self.next_document_id.wrapping_add(1).max(1);
        id
    }

    /// Anti-split-brain open: returns the existing `DocumentId` when the
    /// draft is already open in any pane, otherwise invokes `load` and
    /// registers a single clean document instance.
    pub(in crate::app) fn open_or_reuse_clean_document(
        &mut self,
        draft_id: &str,
        load: impl FnOnce() -> Option<(String, ParagraphTree)>,
        read_only: bool,
    ) -> Option<DocumentId> {
        if let Some(existing) = self.document_id_by_draft_id(draft_id) {
            return Some(existing);
        }
        let (loaded_id, tree) = load()?;
        if let Some(existing) = self.document_id_by_draft_id(&loaded_id) {
            return Some(existing);
        }
        Some(self.add_clean_document_from_tree(loaded_id, tree, read_only))
    }

    /// Recovery open: if `draft_id` is already open in any pane,
    /// replaces its buffer in place (preserving the single shared
    /// instance invariant); otherwise registers a fresh clean document.
    pub(in crate::app) fn replace_or_add_clean_document(
        &mut self,
        draft_id: String,
        tree: ParagraphTree,
        read_only: bool,
    ) -> DocumentId {
        if let Some(existing_id) = self.document_id_by_draft_id(&draft_id) {
            if let Some(doc) = self.document_mut(existing_id) {
                let recovered_snapshot = tree.snapshot();
                doc.buffer.set_tree(tree, None);
                doc.mark_compacted(recovered_snapshot);
                doc.mark_clean_and_clear_error();
            }
            existing_id
        } else {
            self.add_clean_document_from_tree(draft_id, tree, read_only)
        }
    }

    /// Updates the default typesetting profile for future documents and
    /// propagates it to every open document, resetting pane layout caches,
    /// viewports, draw stamps, and diff inline cache when the active
    /// projection mode changes.
    pub(in crate::app) fn set_typeset_profile(&mut self, profile: TypesetProfile) {
        self.typeset_profile = profile;
        self.outline_cache.cache_key = None;
        let mut projection_changed = false;
        for doc in &mut self.documents {
            if doc.buffer.set_typeset_profile(profile) {
                projection_changed = true;
            }
        }
        if projection_changed {
            let active_pane_idx = self.active_pane.index();
            for (idx, pane) in self.panes.iter_mut().enumerate() {
                let (next_cursor, next_anchor) =
                    if let Some(doc) = self.documents.iter().find(|d| d.id == pane.document_id()) {
                        if idx == active_pane_idx {
                            (doc.buffer.cursor(), doc.buffer.selection_anchor())
                        } else {
                            let c = doc.buffer.snap_to_editable_position_at(pane.cursor());
                            let a = pane
                                .selection_anchor()
                                .map(|a| doc.buffer.snap_to_editable_position_at(a))
                                .filter(|&a| a != c);
                            (c, a)
                        }
                    } else {
                        (pane.cursor(), pane.selection_anchor())
                    };
                pane.reset_layout_for_projection(next_cursor, next_anchor);
            }
            if let WorkspaceMode::Split { diff: Some(state) } = &mut self.mode {
                state.cache.inline_cache.clear();
                state.cache.version = state.cache.version.wrapping_add(1);
                self.diff_version = state.cache.version;
            }
        }
    }

    /// Registers a fresh clean document built from an already-streamed
    /// tree: no full-text `String` is materialized on the way in, and
    /// the document starts exactly at its persisted save point.
    pub(in crate::app) fn add_clean_document_from_tree(
        &mut self,
        draft_id: String,
        tree: ParagraphTree,
        read_only: bool,
    ) -> DocumentId {
        debug_assert!(
            self.document_by_draft_id(&draft_id).is_none(),
            "anti-split-brain violation: draft `{draft_id}` is already open"
        );
        let id = self.allocate_document_id();
        let mut buffer = WriterDocumentBuffer::from_tree_with_profile(tree, self.typeset_profile);
        buffer.mark_save_point();
        self.documents
            .push(DocumentState::open_clean(id, draft_id, buffer, read_only));
        id
    }

    /// [`Self::add_clean_document_from_tree`] for a brand-new empty
    /// draft.
    pub(in crate::app) fn add_clean_empty_document(&mut self, draft_id: String) -> DocumentId {
        self.add_clean_document_from_tree(
            draft_id,
            ParagraphTree::from_str_with_metrics("", self.typeset_profile.metrics_config()),
            false,
        )
    }

    pub(in crate::app) fn assign_document_to_pane(
        &mut self,
        pane_id: PaneId,
        document_id: DocumentId,
    ) {
        let idx = match self.document_index(document_id) {
            Some(idx) => idx,
            None => return,
        };
        let buffer = &self.documents[idx].buffer;
        self.panes[pane_id.index()].reset_to_document(document_id, buffer);
        // Phase 4C invariant: split-diff requires split mode with two
        // distinct documents. Any reassignment that breaks that (same
        // document in both panes, or split off) turns diff mode off.
        let distinct = self.panes[0].document_id() != self.panes[1].document_id();
        if !self.is_split() || !distinct {
            self.clear_split_diff_state();
        }
    }

    /// Removes documents no pane references (post-flush cleanup after a
    /// pane switched documents or split mode was turned off). In single
    /// mode only the active pane's document survives: the hidden
    /// Secondary pane is rebound to it so it can never pin (or later
    /// resurrect) the boot draft after a switch/new/recovery.
    pub(in crate::app) fn close_unreferenced_documents(&mut self) {
        if !self.is_split() {
            let active_id = self.active_document_id();
            if self.pane(PaneId::Secondary).document_id() != active_id {
                if let Some(idx) = self.document_index(active_id) {
                    let buffer = &self.documents[idx].buffer;
                    self.panes[PaneId::Secondary.index()].reset_to_document(active_id, buffer);
                } else {
                    self.panes[PaneId::Secondary.index()].set_document_id(active_id);
                }
            }
            self.documents.retain(|d| d.id == active_id);
            return;
        }
        let referenced: Vec<DocumentId> = self.panes.iter().map(|p| p.document_id()).collect();
        self.documents.retain(|d| referenced.contains(&d.id));
    }
}
