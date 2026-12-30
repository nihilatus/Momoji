//! Mutually-exclusive editor overlays (`FuriganaEdit | Lexicon`), immutable
//! binding tokens, and the derived [`ImeTarget`] focus boundary.
//!
//! Phase 2 registers the state machine, IME isolation, and modal preemption
//! contract; Phase 4A/4B will wire user-facing invocation shortcuts and final
//! widget rendering.

pub use super::lexicon_overlay::{
    LexiconCandidate, LexiconCandidateKind, LexiconEntrySummary, LexiconOverlayState,
    LexiconSynonymGroupState,
};
pub use super::zhuyin_overlay::{ZhuyinCandidate, ZhuyinOverlayState};
use super::{ModalKeyResult, ModalTouchResult};
use crate::app::keymap::{AppCommand, KeyDecision};
use crate::app::menu::TouchOutcome;
use crate::app::ruby_utils::{
    sanitize_ruby_text, truncate_to_grapheme_limit, MAX_RUBY_READING_GRAPHEMES,
};
use crate::app::{
    AutoRubyCommitPolicy, CommitImeOptions, DocumentId, PaneId, RefreshMode, WriterApp,
};
use crate::hardware::HardwareBackend;
use crate::kernel::{HardwareKeyStroke, ImePrefs};
use crate::ui::{FuriganaOverlayLayout, LexiconOverlayLayout, ZhuyinOverlayLayout};
use crate::writer::buffer::DocumentEditKind;
use crate::writer::inline_text::{plan_replacement, project_paragraph_with_mode};
use std::ops::Range;

/// Immutable anchor captured when an [`EditorOverlay`] opens so delayed
/// commits or lookups fail safely if the underlying buffer/pane changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayBindingToken {
    pub pane_id: PaneId,
    pub doc_id: DocumentId,
    pub doc_generation: u64,
    pub edit_version: u64,
    pub raw_range: Range<usize>,
}

/// Explicit reason an [`OverlayBindingToken`] is no longer valid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BindingInvalidReason {
    PaneChanged,
    DocumentChanged,
    GenerationChanged,
    EditVersionChanged,
    RangeOutOfBounds,
    ReadOnly,
    DraftFocusMode,
    RubyDisabled,
}

/// Isolated scratch state for the Phase 4B furigana (ruby) editor overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuriganaEditState {
    pub binding: OverlayBindingToken,
    pub base_text: String,
    pub reading_input: String,
    pub reading_cursor: usize,
    pub had_existing_ruby: bool,
    pub saved_body_ime_mode: ImePrefs,
    /// In-memory IME preferences scoped strictly to the ruby field so
    /// `AppConfig.ime` is never mutated while editing furigana.
    pub ruby_ime_prefs: ImePrefs,
}

/// Mutually-exclusive secondary editor overlay registered in
/// [`super::ActiveModal`] strictly below `Recovery`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorOverlay {
    FuriganaEdit(FuriganaEditState),
    Lexicon(LexiconOverlayState),
    ZhuyinLookup(ZhuyinOverlayState),
}

/// Cached hit-test layout for the currently open [`EditorOverlay`].
///
/// Lives outside [`EditorOverlay`] because overlay layouts contain `f32`
/// rectangles and only implement `PartialEq`, while the overlay state derives
/// `Eq`.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::app) enum EditorOverlayLayout {
    Furigana(FuriganaOverlayLayout),
    Lexicon(LexiconOverlayLayout),
    Zhuyin(ZhuyinOverlayLayout),
}

/// Single authoritative IME owner, always derived from
/// [`WriterApp::editor_overlay`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImeTarget {
    BodyEditor,
    RubyField,
}

impl WriterApp {
    pub fn editor_overlay(&self) -> Option<&EditorOverlay> {
        self.editor_overlay.as_ref()
    }

    /// Derived IME ownership; never stored as a parallel boolean.
    pub fn ime_target(&self) -> ImeTarget {
        match self.editor_overlay.as_ref() {
            Some(EditorOverlay::FuriganaEdit(_)) => ImeTarget::RubyField,
            Some(EditorOverlay::Lexicon(_) | EditorOverlay::ZhuyinLookup(_)) | None => {
                ImeTarget::BodyEditor
            }
        }
    }

    pub fn capture_binding_token(&self, raw_range: Range<usize>) -> OverlayBindingToken {
        let buf = self.doc_buffer();
        OverlayBindingToken {
            pane_id: self.active_pane_id(),
            doc_id: self.active_document_id(),
            doc_generation: buf.doc_generation(),
            edit_version: buf.edit_version(),
            raw_range,
        }
    }

    pub fn validate_binding_token(
        &self,
        token: &OverlayBindingToken,
        require_writable: bool,
    ) -> Result<(), BindingInvalidReason> {
        if self.active_pane_id() != token.pane_id {
            return Err(BindingInvalidReason::PaneChanged);
        }
        if self.active_document_id() != token.doc_id {
            return Err(BindingInvalidReason::DocumentChanged);
        }
        let doc = self.active_document();
        if doc.buffer.doc_generation() != token.doc_generation {
            return Err(BindingInvalidReason::GenerationChanged);
        }
        if doc.buffer.edit_version() != token.edit_version {
            return Err(BindingInvalidReason::EditVersionChanged);
        }
        if token.raw_range.start > token.raw_range.end
            || token.raw_range.end > doc.buffer.byte_len()
        {
            return Err(BindingInvalidReason::RangeOutOfBounds);
        }
        if require_writable {
            // Unified blocking priority (mirrors `keymap.rs`): draft-focus first, then read-only.
            if self.config().draft_focus_mode {
                return Err(BindingInvalidReason::DraftFocusMode);
            }
            if doc.is_read_only() {
                return Err(BindingInvalidReason::ReadOnly);
            }
        }
        Ok(())
    }

    /// Enters the isolated furigana editing overlay on `raw_range`.
    pub fn open_furigana_edit(
        &mut self,
        raw_range: Range<usize>,
        base_text: impl Into<String>,
        initial_reading: impl Into<String>,
    ) -> Result<RefreshMode, BindingInvalidReason> {
        let initial = initial_reading.into();
        let had_existing_ruby = !sanitize_ruby_text(&initial).trim().is_empty();
        self.open_furigana_edit_inner(raw_range, base_text, initial, had_existing_ruby)
    }

    pub(super) fn open_furigana_edit_inner(
        &mut self,
        raw_range: Range<usize>,
        base_text: impl Into<String>,
        initial_reading: impl Into<String>,
        had_existing_ruby: bool,
    ) -> Result<RefreshMode, BindingInvalidReason> {
        if !self.typeset_profile.ruby_features_enabled {
            return Err(BindingInvalidReason::RubyDisabled);
        }
        if self.config().draft_focus_mode {
            return Err(BindingInvalidReason::DraftFocusMode);
        }
        if self.active_document().is_read_only() {
            return Err(BindingInvalidReason::ReadOnly);
        }
        let _ = self.close_editor_overlay_inner();
        self.menu.close();
        let _ = self.commit_ime_into_active_document_with(CommitImeOptions {
            show_read_only_notice: false,
            sync_inactive_pane: true,
            clear_phantom_gap: true,
            reset_viewport: false,
            auto_ruby: AutoRubyCommitPolicy::FollowConfig,
        });
        self.last_candidate_bar = None;
        self.last_editor_overlay_layout = None;
        self.clear_phantom_gap();

        let token = self.capture_binding_token(raw_range);
        self.validate_binding_token(&token, true)?;

        let saved_body_ime_mode = self.config().ime;
        let ruby_ime_prefs = ImePrefs {
            native_mode: true,
            ..saved_body_ime_mode
        };
        let sanitized = sanitize_ruby_text(&initial_reading.into());
        let reading_input = truncate_to_grapheme_limit(&sanitized, MAX_RUBY_READING_GRAPHEMES);
        let reading_cursor = reading_input.len();
        self.ime.set_learning_enabled(false);
        self.editor_overlay = Some(EditorOverlay::FuriganaEdit(FuriganaEditState {
            binding: token,
            base_text: base_text.into(),
            reading_input,
            reading_cursor,
            had_existing_ruby,
            saved_body_ime_mode,
            ruby_ime_prefs,
        }));
        Ok(RefreshMode::ForceFull)
    }

    /// Enters the lexicon lookup overlay on `raw_range` (read-only allowed).
    pub fn open_lexicon_overlay(
        &mut self,
        raw_range: Range<usize>,
        query_word: impl Into<String>,
    ) -> Result<RefreshMode, BindingInvalidReason> {
        let _ = self.close_editor_overlay_inner();
        self.menu.close();
        let read_only = self.active_document().is_read_only();
        if read_only {
            let _ = self.ime.discard_composition();
        } else {
            let _ = self.commit_ime_into_active_document_with(CommitImeOptions {
                show_read_only_notice: false,
                sync_inactive_pane: true,
                clear_phantom_gap: true,
                reset_viewport: false,
                auto_ruby: AutoRubyCommitPolicy::FollowConfig,
            });
        }
        self.last_candidate_bar = None;
        self.last_editor_overlay_layout = None;
        self.clear_phantom_gap();

        let token = self.capture_binding_token(raw_range);
        self.validate_binding_token(&token, false)?;

        let overlay_read_only = read_only || self.config().draft_focus_mode;
        let state = super::lexicon_overlay::build_lexicon_overlay_state(
            token,
            query_word.into(),
            None,
            overlay_read_only,
            self.lexicon(),
        );
        self.editor_overlay = Some(EditorOverlay::Lexicon(state));
        Ok(RefreshMode::ForceFull)
    }

    /// Shared cleanup path used by both explicit close and
    /// [`WriterApp::teardown_transient_modes`].
    pub(in crate::app) fn close_editor_overlay_inner(&mut self) -> bool {
        let Some(overlay) = self.editor_overlay.take() else {
            self.last_editor_overlay_layout = None;
            return false;
        };
        match overlay {
            EditorOverlay::FuriganaEdit(state) => {
                let _ = self.ime.discard_composition();
                if self.config().ime != state.saved_body_ime_mode {
                    let saved = state.saved_body_ime_mode;
                    self.update_config(|config| config.ime = saved);
                }
                self.ime.set_learning_enabled(true);
            }
            EditorOverlay::Lexicon(_) | EditorOverlay::ZhuyinLookup(_) => {}
        }
        self.last_candidate_bar = None;
        self.last_editor_overlay_layout = None;
        true
    }

    /// Applies an atomic single-paragraph replacement anchored by `binding`
    /// and closes the active overlay. Skips buffer mutation when the resulting
    /// raw slice is unchanged, and aborts with `stale_binding_notice` if the
    /// binding range no longer sits inside one paragraph body.
    pub(in crate::app) fn apply_overlay_atomic_replacement(
        &mut self,
        binding: &OverlayBindingToken,
        replacement: &str,
        stale_binding_notice: &str,
    ) -> RefreshMode {
        let plan = {
            let buf = self.doc_buffer();
            let start_para = buf
                .paragraph_tree()
                .para_idx_at_byte(binding.raw_range.start);
            let end_probe = if binding.raw_range.start == binding.raw_range.end {
                binding.raw_range.start
            } else {
                binding.raw_range.end.saturating_sub(1)
            };
            let end_para = buf.paragraph_tree().para_idx_at_byte(end_probe);
            let (para_start, body_end, _) = buf.paragraph_raw_bounds_at(binding.raw_range.start);
            if start_para != end_para
                || binding.raw_range.start < para_start
                || binding.raw_range.end > body_end
            {
                None
            } else {
                let body = buf.slice_cow(para_start..body_end);
                let projected = project_paragraph_with_mode(&body, buf.projection_mode());
                let rel_range =
                    (binding.raw_range.start - para_start)..(binding.raw_range.end - para_start);
                let mut planned = plan_replacement(&projected, rel_range, replacement);
                planned.raw_span.start += para_start;
                planned.raw_span.end += para_start;
                planned.post_cursor += para_start;
                Some(planned)
            }
        };

        let Some(plan) = plan else {
            let _ = self.close_editor_overlay_inner();
            self.set_notice(stale_binding_notice);
            return RefreshMode::ForceFull;
        };

        // Skip mutation if the resulting raw text is identical (no undo pollution, no doc_dirty).
        let unchanged = self.doc_buffer().slice_cow(plan.raw_span.clone()) == plan.replacement;
        if !unchanged {
            let changed = self.doc_buffer_mut().replace_range(
                plan.raw_span.start,
                plan.raw_span.end,
                &plan.replacement,
                Some(plan.post_cursor),
                None,
                DocumentEditKind::Atomic,
            );
            if changed {
                self.mark_doc_dirty();
                self.clear_phantom_gap();
                self.workspace.sync_active_pane_from_buffer();
                self.workspace.sync_inactive_pane_with_document();
                self.viewport_mut().reset_to_cursor();
                self.sync_split_diff_other_viewport();
            }
        }
        let _ = self.close_editor_overlay_inner();
        RefreshMode::ForceFull
    }

    pub fn close_editor_overlay(&mut self) -> RefreshMode {
        if self.close_editor_overlay_inner() {
            RefreshMode::ForceFull
        } else {
            RefreshMode::None
        }
    }
}

#[cfg(test)]
pub(super) fn resolve_key(stroke: HardwareKeyStroke) -> KeyDecision {
    if let Some(cmd) = crate::app::keymap::resolve_frontlight_key(stroke) {
        return KeyDecision::Command(cmd);
    }
    if crate::app::keymap::is_global_refresh_key(stroke) {
        return KeyDecision::Command(AppCommand::ForceFullRefresh);
    }
    if !stroke.ctrl && !stroke.alt {
        return KeyDecision::RouteToIme;
    }
    KeyDecision::Ignore
}

pub(super) fn is_open(app: &WriterApp) -> bool {
    app.editor_overlay.is_some()
}

pub(super) fn is_visible_in_render_stack(app: &WriterApp) -> bool {
    app.active_modal() == Some(super::ActiveModal::EditorOverlay)
}

pub(super) fn needs_fast_timer_tick(_app: &WriterApp) -> bool {
    false
}

pub(super) fn handle_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> ModalKeyResult {
    if crate::app::keymap::is_global_refresh_key(stroke) {
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Command(AppCommand::ForceFullRefresh),
        };
    }
    match app.editor_overlay.as_ref() {
        Some(EditorOverlay::Lexicon(_)) => super::lexicon_overlay::handle_lexicon_key(app, stroke),
        Some(EditorOverlay::ZhuyinLookup(_)) => {
            super::zhuyin_overlay::handle_zhuyin_key(app, stroke)
        }
        Some(EditorOverlay::FuriganaEdit(_)) | None => {
            super::furigana_edit::handle_furigana_key(app, stroke)
        }
    }
}

pub(super) fn handle_touch<H: HardwareBackend>(
    app: &mut WriterApp,
    _hw: &mut H,
    _lw: usize,
    _lh: usize,
    lx: f32,
    ly: f32,
) -> ModalTouchResult {
    if matches!(app.editor_overlay, Some(EditorOverlay::Lexicon(_))) {
        return super::lexicon_overlay::handle_lexicon_touch(app, lx, ly);
    }
    if matches!(app.editor_overlay, Some(EditorOverlay::ZhuyinLookup(_))) {
        return super::zhuyin_overlay::handle_zhuyin_touch(app, lx, ly);
    }
    if matches!(app.editor_overlay, Some(EditorOverlay::FuriganaEdit(_))) {
        return super::furigana_edit::handle_furigana_touch(app, lx, ly);
    }
    // Swallow touches while an EditorOverlay is open so they never fall
    // through to body paging, pane switching, or outline taps.
    ModalTouchResult::Outside {
        outcome: TouchOutcome::None,
        refresh: RefreshMode::None,
    }
}

pub(super) fn render(app: &mut WriterApp) {
    match app.editor_overlay.as_ref() {
        Some(EditorOverlay::Lexicon(_)) => {
            super::lexicon_overlay::render_lexicon_overlay_surface(app);
        }
        Some(EditorOverlay::ZhuyinLookup(_)) => {
            super::zhuyin_overlay::render_zhuyin_overlay_surface(app);
        }
        Some(EditorOverlay::FuriganaEdit(_)) => {
            super::furigana_edit::render_furigana_overlay_surface(app);
        }
        None => {}
    }
}
