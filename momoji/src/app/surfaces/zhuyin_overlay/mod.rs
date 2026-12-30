//! App-side Daqian Zhuyin reverse-lookup overlay (`ZhuyinLookup`).
//!
//! Binds to either an empty cursor range (forward insertion allowed even in
//! `draft_focus_mode`) or a single-paragraph selection (replacement), queries
//! the optional `MMZY` v1 `ZhuyinStore`, enriches hits with `MMLX` v2 / static
//! homophone brief notes, and jumps directly to `LexiconOverlay` on `Tab`.

mod input;

pub(super) use input::{handle_zhuyin_key, handle_zhuyin_touch};

use super::editor_overlay::{EditorOverlay, EditorOverlayLayout, OverlayBindingToken};
use crate::app::{AutoRubyCommitPolicy, CommitImeOptions, RefreshMode, WriterApp};
use crate::lexicon::zhuyin::DaqianComposer;
use crate::lexicon::{CompositeLexicon, LexiconQuery};
use crate::locale::active::NOTICE_LEXICON_MULTI_PARA as NOTICE_MULTI_PARA;
use crate::ui::{render_zhuyin_overlay, ZhuyinCandidateView, ZhuyinOverlayView};

const MAX_ZHUYIN_RESULTS: usize = 36;

/// One ranked Japanese candidate displayed in [`ZhuyinOverlayState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZhuyinCandidate {
    pub surface: String,
    pub reading: String,
    pub brief_note: String,
    pub has_okurigana: bool,
    pub in_lexicon: bool,
    pub tone_exact: bool,
}

/// Runtime state for the Daqian Zhuyin reverse-lookup card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZhuyinOverlayState {
    pub binding: OverlayBindingToken,
    pub composer: DaqianComposer,
    pub read_only: bool,
    pub index_available: bool,
    pub candidates: Vec<ZhuyinCandidate>,
    pub selected_index: usize,
}

pub(super) fn refresh_zhuyin_candidates(
    state: &mut ZhuyinOverlayState,
    lexicon: &CompositeLexicon,
) {
    state.candidates.clear();
    state.selected_index = 0;
    let Some(store) = lexicon.zhuyin() else {
        state.index_available = false;
        return;
    };
    state.index_available = true;
    let query = state.composer.query_syllables();
    if query.is_empty() {
        return;
    }
    let hits = store.search(&query, MAX_ZHUYIN_RESULTS);
    state.candidates.reserve(hits.len());
    for hit in hits {
        let brief_note = lexicon
            .lookup_brief_note(&hit.reading, &hit.surface)
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                lexicon
                    .lookup_entries(&hit.surface)
                    .into_iter()
                    .find(|e| !e.brief_note.trim().is_empty())
                    .map(|e| e.brief_note)
            })
            .unwrap_or_default();
        state.candidates.push(ZhuyinCandidate {
            surface: hit.surface,
            reading: hit.reading,
            brief_note,
            has_okurigana: hit.has_okurigana,
            in_lexicon: hit.in_lexicon,
            tone_exact: hit.tone_exact,
        });
    }
}

impl WriterApp {
    /// Opens the Daqian Zhuyin reverse-lookup card (bound to `Ctrl+F` /
    /// `Shift+F3`). Forward insertion at an empty cursor is permitted even in
    /// `draft_focus_mode`; replacing an active selection is blocked there.
    pub fn open_zhuyin_from_cursor(&mut self) -> RefreshMode {
        let _ = self.close_editor_overlay_inner();
        self.menu.close();
        let doc_read_only = self.active_document().is_read_only();
        if doc_read_only {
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

        let (raw_range, is_selection) = {
            let buf = self.doc_buffer();
            if let Some((sel_start, sel_end)) = buf.selection_range() {
                if sel_start < sel_end {
                    let start_para = buf.paragraph_tree().para_idx_at_byte(sel_start);
                    let end_para = buf
                        .paragraph_tree()
                        .para_idx_at_byte(sel_end.saturating_sub(1));
                    let (_, body_end, _) = buf.paragraph_raw_bounds_at(sel_start);
                    if start_para != end_para || sel_end > body_end {
                        self.set_notice(NOTICE_MULTI_PARA);
                        return RefreshMode::QualityGc16;
                    }
                    (sel_start..sel_end, true)
                } else {
                    let cursor = buf.snap_to_editable_position_at(buf.cursor());
                    (cursor..cursor, false)
                }
            } else {
                let cursor = buf.snap_to_editable_position_at(buf.cursor());
                (cursor..cursor, false)
            }
        };

        let token = self.capture_binding_token(raw_range);
        if self.validate_binding_token(&token, false).is_err() {
            return RefreshMode::None;
        }
        let overlay_read_only = doc_read_only || (is_selection && self.config().draft_focus_mode);
        let index_available = self.lexicon().zhuyin().is_some();
        self.editor_overlay = Some(EditorOverlay::ZhuyinLookup(ZhuyinOverlayState {
            binding: token,
            composer: DaqianComposer::new(),
            read_only: overlay_read_only,
            index_available,
            candidates: Vec::new(),
            selected_index: 0,
        }));
        RefreshMode::ForceFull
    }
}

pub(super) fn render_zhuyin_overlay_surface(app: &mut WriterApp) {
    let Some(EditorOverlay::ZhuyinLookup(state)) = app.editor_overlay.as_ref().cloned() else {
        app.last_editor_overlay_layout = None;
        return;
    };
    let zhuyin_display = state.composer.display_text();
    let candidates: Vec<ZhuyinCandidateView<'_>> = state
        .candidates
        .iter()
        .map(|cand| ZhuyinCandidateView {
            surface: &cand.surface,
            reading: &cand.reading,
            brief_note: &cand.brief_note,
            has_okurigana: cand.has_okurigana,
            in_lexicon: cand.in_lexicon,
            tone_exact: cand.tone_exact,
        })
        .collect();
    let view = ZhuyinOverlayView {
        zhuyin_display: &zhuyin_display,
        invalid_active: state.composer.has_invalid_active(),
        index_available: state.index_available,
        read_only: state.read_only,
        candidates: &candidates,
        selected_index: state.selected_index,
    };
    let layout = render_zhuyin_overlay(app.display.logical_canvas_mut(), &mut app.fonts, &view);
    app.last_editor_overlay_layout = Some(EditorOverlayLayout::Zhuyin(layout));
}
