//! Mutually-exclusive editor overlays (`FuriganaEdit | Lexicon`), immutable
//! binding tokens, and the derived [`ImeTarget`] focus boundary.
//!
//! Phase 2 registers the state machine, IME isolation, and modal preemption
//! contract; Phase 4A/4B will wire user-facing invocation shortcuts and final
//! widget rendering.

use super::{ModalKeyResult, ModalTouchResult};
use crate::app::keyboard::{sanitize_ruby_text, CommitImeOptions};
use crate::app::keymap::{AppCommand, KeyDecision};
use crate::app::menu::TouchOutcome;
use crate::app::{DocumentId, PaneId, RefreshMode, WriterApp};
use crate::hardware::HardwareBackend;
use crate::ime::ImePhase;
use crate::kernel::{HardwareKeyStroke, ImePrefs, KeyCode};
use crate::writer::cjk_rules::{next_cluster_end, prev_cluster_start, snap_to_cluster_boundary};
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
}

/// Isolated scratch state for the Phase 4B furigana (ruby) editor overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FuriganaEditState {
    pub binding: OverlayBindingToken,
    pub base_text: String,
    pub reading_input: String,
    pub reading_cursor: usize,
    pub saved_body_ime_mode: ImePrefs,
    /// In-memory IME preferences scoped strictly to the ruby field so
    /// `AppConfig.ime` is never mutated while editing furigana.
    pub ruby_ime_prefs: ImePrefs,
}

/// Placeholder state for the Phase 4A offline lexicon lookup overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconOverlayState {
    pub binding: OverlayBindingToken,
    pub query_word: String,
    pub read_only: bool,
    pub selected_index: usize,
}

/// Mutually-exclusive secondary editor overlay registered in
/// [`super::ActiveModal`] strictly below `Recovery`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorOverlay {
    FuriganaEdit(FuriganaEditState),
    Lexicon(LexiconOverlayState),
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
            Some(EditorOverlay::Lexicon(_)) | None => ImeTarget::BodyEditor,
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
        });
        self.last_candidate_bar = None;
        self.clear_phantom_gap();

        let token = self.capture_binding_token(raw_range);
        self.validate_binding_token(&token, true)?;

        let saved_body_ime_mode = self.config().ime;
        let ruby_ime_prefs = ImePrefs {
            japanese_mode: true,
            ..saved_body_ime_mode
        };
        let reading_input = sanitize_ruby_text(&initial_reading.into());
        let reading_cursor = reading_input.len();
        self.ime.set_learning_enabled(false);
        self.editor_overlay = Some(EditorOverlay::FuriganaEdit(FuriganaEditState {
            binding: token,
            base_text: base_text.into(),
            reading_input,
            reading_cursor,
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
            });
        }
        self.last_candidate_bar = None;
        self.clear_phantom_gap();

        let token = self.capture_binding_token(raw_range);
        self.validate_binding_token(&token, false)?;

        let overlay_read_only = read_only || self.config().draft_focus_mode;
        self.editor_overlay = Some(EditorOverlay::Lexicon(LexiconOverlayState {
            binding: token,
            query_word: query_word.into(),
            read_only: overlay_read_only,
            selected_index: 0,
        }));
        Ok(RefreshMode::ForceFull)
    }

    /// Shared cleanup path used by both explicit close and
    /// [`WriterApp::teardown_transient_modes`].
    pub(in crate::app) fn close_editor_overlay_inner(&mut self) -> bool {
        let Some(overlay) = self.editor_overlay.take() else {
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
            EditorOverlay::Lexicon(_) => {}
        }
        self.last_candidate_bar = None;
        true
    }

    pub fn close_editor_overlay(&mut self) -> RefreshMode {
        if self.close_editor_overlay_inner() {
            RefreshMode::ForceFull
        } else {
            RefreshMode::None
        }
    }
}

pub(in crate::app) fn resolve_key(stroke: HardwareKeyStroke) -> KeyDecision {
    if stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::R {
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
    if stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::R {
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Command(AppCommand::ForceFullRefresh),
        };
    }
    let is_furigana = matches!(app.editor_overlay, Some(EditorOverlay::FuriganaEdit(_)));
    if !is_furigana {
        if !stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::Escape {
            let _ = app.close_editor_overlay_inner();
            return ModalKeyResult::CloseOnly {
                refresh: RefreshMode::ForceFull,
                decision: KeyDecision::Ignore,
            };
        }
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        };
    }

    // Deterministic double-Esc inside FuriganaEdit:
    // 1st Esc discards active IME straight to Idle; 2nd Esc closes overlay.
    if !stroke.ctrl && !stroke.alt && !stroke.shift && stroke.key == KeyCode::Escape {
        if app.ime.phase() != ImePhase::Idle {
            let _ = app.ime.discard_composition();
            app.last_candidate_bar = None;
            return ModalKeyResult::Consumed {
                refresh: RefreshMode::QualityGc16,
                decision: KeyDecision::RouteToIme,
            };
        }
        let _ = app.close_editor_overlay_inner();
        return ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Ignore,
        };
    }

    if app.ime.phase() == ImePhase::Idle && !stroke.ctrl && !stroke.alt {
        match stroke.key {
            KeyCode::Enter | KeyCode::Tab => {
                // Swallow idle Enter/Tab so `ime::handle_idle_key` never emits "\n".
                return ModalKeyResult::Consumed {
                    refresh: RefreshMode::None,
                    decision: KeyDecision::Ignore,
                };
            }
            KeyCode::Backspace
            | KeyCode::ForwardDelete
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::Home
            | KeyCode::End => {
                let refresh = edit_ruby_field_idle_key(app, stroke.key);
                return ModalKeyResult::Consumed {
                    refresh,
                    decision: KeyDecision::Ignore,
                };
            }
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown => {
                return ModalKeyResult::Consumed {
                    refresh: RefreshMode::None,
                    decision: KeyDecision::Ignore,
                };
            }
            _ => {}
        }
    }

    let refresh = app.route_ruby_field_ime(stroke);
    ModalKeyResult::Consumed {
        refresh,
        decision: KeyDecision::RouteToIme,
    }
}

fn edit_ruby_field_idle_key(app: &mut WriterApp, key: KeyCode) -> RefreshMode {
    let Some(EditorOverlay::FuriganaEdit(state)) = app.editor_overlay.as_mut() else {
        return RefreshMode::None;
    };
    let cursor = snap_to_cluster_boundary(&state.reading_input, state.reading_cursor);
    state.reading_cursor = cursor;
    let changed = match key {
        KeyCode::Backspace => {
            if cursor == 0 {
                false
            } else {
                let prev = prev_cluster_start(&state.reading_input, cursor);
                state.reading_input.drain(prev..cursor);
                state.reading_cursor = prev;
                true
            }
        }
        KeyCode::ForwardDelete => {
            if cursor >= state.reading_input.len() {
                false
            } else {
                let next = next_cluster_end(&state.reading_input, cursor);
                state.reading_input.drain(cursor..next);
                true
            }
        }
        KeyCode::Left => {
            if cursor == 0 {
                false
            } else {
                state.reading_cursor = prev_cluster_start(&state.reading_input, cursor);
                true
            }
        }
        KeyCode::Right => {
            if cursor >= state.reading_input.len() {
                false
            } else {
                state.reading_cursor = next_cluster_end(&state.reading_input, cursor);
                true
            }
        }
        KeyCode::Home => {
            if cursor == 0 {
                false
            } else {
                state.reading_cursor = 0;
                true
            }
        }
        KeyCode::End => {
            let len = state.reading_input.len();
            if cursor == len {
                false
            } else {
                state.reading_cursor = len;
                true
            }
        }
        _ => false,
    };
    if changed {
        RefreshMode::QualityGc16
    } else {
        RefreshMode::None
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
    if app.ime_target() == ImeTarget::RubyField {
        if let Some(tap) = app
            .last_candidate_bar
            .as_ref()
            .and_then(|bar| bar.hit_test(lx, ly))
        {
            if let Some((kind, refresh)) = app.apply_candidate_bar_tap(tap) {
                return ModalTouchResult::Consumed {
                    outcome: TouchOutcome::CandidateBar(kind),
                    refresh,
                };
            }
        }
    }
    // Swallow touches while an EditorOverlay is open so they never fall
    // through to body paging, pane switching, or outline taps.
    ModalTouchResult::Outside {
        outcome: TouchOutcome::None,
        refresh: RefreshMode::None,
    }
}

pub(super) fn render(_app: &mut WriterApp) {
    // Phase 2 no-op stub: final Lexicon (Phase 4A) and FuriganaEdit (Phase 4B)
    // widgets will render here while keeping current simulator golden hashes unchanged.
}
