//! IME routing bridge and unified composition-commit helper.

use crate::app::{EditorOverlay, ImeTarget, RefreshMode, WriterApp, READ_ONLY_NOTICE};
use crate::ime::{CommittedConversion, ImeKeyOutcome, ImePhase};
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::writer::cjk_rules::{grapheme_count, prev_cluster_start, snap_to_cluster_boundary};
use unicode_segmentation::UnicodeSegmentation;

/// Maximum Extended Grapheme Clusters allowed inside `FuriganaEditState.reading_input`.
pub(in crate::app) const MAX_RUBY_READING_GRAPHEMES: usize = 64;

/// Controls whether a flushed IME conversion applies automatic Kanji furigana.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(in crate::app) enum AutoRubyCommitPolicy {
    #[default]
    FollowConfig,
    ForceEnable,
    ForceDisable,
}

/// Side-effect switches for
/// [`WriterApp::commit_ime_into_active_document_with`]. Defaults match
/// the plain commit path: read-only notice shown, no phantom clear,
/// no inactive-pane sync, viewport reset to the cursor.
#[derive(Debug, Clone, Copy)]
pub(in crate::app) struct CommitImeOptions {
    pub show_read_only_notice: bool,
    pub sync_inactive_pane: bool,
    pub clear_phantom_gap: bool,
    pub reset_viewport: bool,
    pub auto_ruby: AutoRubyCommitPolicy,
}

impl Default for CommitImeOptions {
    fn default() -> Self {
        Self {
            show_read_only_notice: true,
            sync_inactive_pane: false,
            clear_phantom_gap: false,
            reset_viewport: true,
            auto_ruby: AutoRubyCommitPolicy::FollowConfig,
        }
    }
}

/// Strips line breaks and inline ruby delimiters so secondary furigana text
/// can never corrupt `｜base《reading》` syntax.
pub(in crate::app) fn sanitize_ruby_text(text: &str) -> String {
    text.chars()
        .filter(|&c| !matches!(c, '\n' | '\r' | '｜' | '《' | '》'))
        .collect()
}

/// Truncates `text` to at most `max_graphemes` Extended Grapheme Clusters.
pub(in crate::app) fn truncate_to_grapheme_limit(text: &str, max_graphemes: usize) -> String {
    match text.grapheme_indices(true).nth(max_graphemes) {
        Some((byte_idx, _)) => text[..byte_idx].to_string(),
        None => text.to_string(),
    }
}

impl WriterApp {
    /// Applies committed text (and any punctuation-shortcut deletions)
    /// strictly inside `FuriganaEditState.reading_input`. Never mutates the
    /// active manuscript buffer or dirty tracking.
    pub(in crate::app) fn insert_ruby_text_into_overlay(
        &mut self,
        raw_commit: &str,
        delete_before_chars: usize,
    ) -> bool {
        let Some(EditorOverlay::FuriganaEdit(state)) = self.editor_overlay.as_mut() else {
            return false;
        };
        let sanitized = sanitize_ruby_text(raw_commit);
        let mut cursor = snap_to_cluster_boundary(&state.reading_input, state.reading_cursor);
        let mut changed = false;
        let mut delete_start = cursor;
        for _ in 0..delete_before_chars {
            if delete_start == 0 {
                break;
            }
            delete_start = prev_cluster_start(&state.reading_input, delete_start);
        }
        if delete_start < cursor {
            state.reading_input.drain(delete_start..cursor);
            cursor = delete_start;
            changed = true;
        }
        if !sanitized.is_empty() {
            let current_count = grapheme_count(&state.reading_input);
            let remaining = MAX_RUBY_READING_GRAPHEMES.saturating_sub(current_count);
            let accepted = truncate_to_grapheme_limit(&sanitized, remaining);
            if !accepted.is_empty() {
                state.reading_input.insert_str(cursor, &accepted);
                cursor += accepted.len();
                changed = true;
            }
        }
        state.reading_cursor = cursor;
        changed
    }

    /// Formats a committed BodyEditor conversion with automatic Kanji Ruby
    /// when enabled and `conversion.surface` is an exact byte prefix of
    /// `commit_text`.
    pub(in crate::app) fn format_body_ime_commit(
        &self,
        commit_text: &str,
        conversion: Option<CommittedConversion>,
        apply_auto_ruby: bool,
    ) -> String {
        if !apply_auto_ruby {
            return commit_text.to_string();
        }
        let Some(conv) = conversion else {
            return commit_text.to_string();
        };
        let Some(trailing) = commit_text.strip_prefix(&conv.surface) else {
            return commit_text.to_string();
        };
        let formatted = super::auto_ruby::format_auto_ruby_conversion(&conv);
        if trailing.is_empty() {
            formatted
        } else {
            format!("{formatted}{trailing}")
        }
    }

    /// Isolated IME routing path for `FuriganaEdit`: uses in-memory
    /// `ruby_ime_prefs`, disables `user_store` learning, uses the ruby field's
    /// own preceding context, and never mutates the body document, dirty
    /// flags, config, or viewport.
    pub(in crate::app) fn route_ruby_field_ime(
        &mut self,
        stroke: HardwareKeyStroke,
    ) -> RefreshMode {
        if self.ime_target() != ImeTarget::RubyField {
            return RefreshMode::None;
        }
        self.ime.set_learning_enabled(false);
        let (mut ruby_prefs, preceding) = match self.editor_overlay.as_ref() {
            Some(EditorOverlay::FuriganaEdit(state)) => {
                let cursor = snap_to_cluster_boundary(&state.reading_input, state.reading_cursor);
                let before = &state.reading_input[..cursor];
                let start = before
                    .char_indices()
                    .rev()
                    .nth(3)
                    .map(|(idx, _)| idx)
                    .unwrap_or(0);
                (state.ruby_ime_prefs, before[start..].to_string())
            }
            _ => return RefreshMode::None,
        };
        let vis_range = self
            .last_candidate_bar
            .as_ref()
            .map(|b| b.visible_range.clone());
        // The furigana card input field and docked CandidateBar are always laid out
        // horizontally, even when the body manuscript uses vertical writing.
        let direction = crate::kernel::WritingDirection::Horizontal;
        let outcome =
            self.ime
                .handle_key(stroke, &mut ruby_prefs, direction, &preceding, vis_range);
        let _ = self.ime.take_last_committed_conversion();
        if let Some(EditorOverlay::FuriganaEdit(state)) = self.editor_overlay.as_mut() {
            state.ruby_ime_prefs = ruby_prefs;
        }
        if self.ime.phase() != ImePhase::CandidateBar {
            self.last_candidate_bar = None;
        }
        match outcome {
            ImeKeyOutcome::Consumed {
                commit_text,
                delete_before_chars,
            } => {
                let _ = self.insert_ruby_text_into_overlay(&commit_text, delete_before_chars);
                RefreshMode::QualityGc16
            }
            // Never fall through to body `handle_direct_edit` while RubyField is active.
            ImeKeyOutcome::NotHandled => RefreshMode::None,
        }
    }

    /// Routes a stroke through the IME (the ime/ module stays the
    /// sole executor of mode toggles and conversion keys), falling
    /// back to direct edits only when the IME was and remains idle.
    pub(super) fn route_through_ime(
        &mut self,
        stroke: HardwareKeyStroke,
        was_menu_open: bool,
    ) -> RefreshMode {
        if self.ime_target() == ImeTarget::RubyField {
            return self.route_ruby_field_ime(stroke);
        }
        let ime_was_active = self.ime.phase() != ImePhase::Idle;
        let was_converting = matches!(
            self.ime.phase(),
            ImePhase::InlineConvert | ImePhase::CandidateBar
        );
        let invert_auto_ruby = was_converting
            && stroke.shift
            && !stroke.ctrl
            && !stroke.alt
            && stroke.key == KeyCode::Enter;
        let was_idle_with_sel = !ime_was_active && self.doc_buffer().has_selection();
        let mut ime_prefs = self.config().ime;
        let preceding = self.doc_buffer().preceding_context(4);
        let vis_range = self
            .last_candidate_bar
            .as_ref()
            .map(|b| b.visible_range.clone());
        let direction = self.config().direction;
        let outcome = self
            .ime
            .handle_key(stroke, &mut ime_prefs, direction, &preceding, vis_range);
        let committed_conversion = self.ime.take_last_committed_conversion();
        if ime_prefs != self.config().ime {
            self.update_config(|config| config.ime = ime_prefs);
        }
        self.observe_learning_dirty();
        match outcome {
            ImeKeyOutcome::Consumed {
                commit_text,
                delete_before_chars,
            } => {
                let sync_snapshot = self.split_diff_sync_snapshot();
                let would_edit = !commit_text.is_empty()
                    || delete_before_chars > 0
                    || self.ime.phase() != ImePhase::Idle;
                if self.active_document().is_read_only() && would_edit {
                    if self.ime.phase() != ImePhase::Idle {
                        let _ = self.ime.flush_and_commit_all();
                        let _ = self.ime.take_last_committed_conversion();
                        self.observe_learning_dirty();
                    }
                    self.last_candidate_bar = None;
                    self.clear_phantom_gap();
                    self.set_notice(READ_ONLY_NOTICE);
                    return if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::QualityGc16
                    };
                }
                self.clear_phantom_gap();
                if !commit_text.is_empty() || delete_before_chars > 0 {
                    let apply_auto_ruby = self.config().auto_ruby_mode ^ invert_auto_ruby;
                    let effective_commit = self.format_body_ime_commit(
                        &commit_text,
                        committed_conversion,
                        apply_auto_ruby,
                    );
                    self.doc_buffer_mut()
                        .apply_ime_commit(&effective_commit, delete_before_chars);
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                } else if was_idle_with_sel && self.ime.phase() != ImePhase::Idle {
                    self.doc_buffer_mut().delete_selection();
                    self.mark_doc_dirty();
                    self.viewport_mut().reset_to_cursor();
                } else {
                    self.viewport_mut().reset_to_cursor();
                }
                if sync_snapshot != self.split_diff_sync_snapshot() {
                    self.sync_split_diff_other_viewport();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    RefreshMode::QualityGc16
                }
            }
            ImeKeyOutcome::NotHandled => {
                if ime_was_active || self.ime.phase() != ImePhase::Idle {
                    return if was_menu_open {
                        RefreshMode::ForceFull
                    } else {
                        RefreshMode::None
                    };
                }
                let sync_snapshot = self.split_diff_sync_snapshot();
                let mode = self.handle_direct_edit(stroke, was_menu_open);
                if sync_snapshot != self.split_diff_sync_snapshot() {
                    self.sync_split_diff_other_viewport();
                }
                if was_menu_open {
                    RefreshMode::ForceFull
                } else {
                    mode
                }
            }
        }
    }

    /// Unified IME composition commit helper with caller-specific side
    /// effects, so menu/persistence/teardown flushes share one commit path
    /// instead of drifting copies.
    pub(in crate::app) fn commit_ime_into_active_document_with(
        &mut self,
        options: CommitImeOptions,
    ) -> bool {
        // Hard safety guard: RubyField composition can NEVER leak into the body document.
        if self.ime_target() == ImeTarget::RubyField {
            let _ = self.ime.discard_composition();
            self.last_candidate_bar = None;
            return false;
        }
        let flushed = self.ime.flush_and_commit_all();
        let committed_conversion = self.ime.take_last_committed_conversion();
        // Committing clauses records selections in the learning store.
        self.observe_learning_dirty();
        if flushed.is_empty() {
            return false;
        }
        if self.active_document().is_read_only() {
            if options.show_read_only_notice {
                self.set_notice(READ_ONLY_NOTICE);
            }
            return false;
        }
        if options.clear_phantom_gap {
            self.clear_phantom_gap();
        }
        #[deny(clippy::wildcard_enum_match_arm)]
        let apply_auto_ruby = match options.auto_ruby {
            AutoRubyCommitPolicy::FollowConfig => self.config().auto_ruby_mode,
            AutoRubyCommitPolicy::ForceEnable => true,
            AutoRubyCommitPolicy::ForceDisable => false,
        };
        let effective_commit =
            self.format_body_ime_commit(&flushed, committed_conversion, apply_auto_ruby);
        self.doc_buffer_mut().insert(&effective_commit);
        self.mark_doc_dirty();
        if options.sync_inactive_pane {
            self.workspace.sync_inactive_pane_with_document();
        }
        if options.reset_viewport {
            self.viewport_mut().reset_to_cursor();
        }
        true
    }
}
