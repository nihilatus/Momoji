//! App-side Dictionary / Homophone / Synonym Lookup Overlay (`LexiconOverlay`).
//!
//! Handles smart markup-safe word extraction (selection, Ruby span,
//! dictionary-guided longest match, `extract_lookup_target` fallback),
//! query assembly over [`CompositeLexicon`], keyboard/touch navigation,
//! atomic single-step replacement with `OverlayBindingToken` validation,
//! and pure view-model rendering via `crate::ui::render_lexicon_overlay`.

use super::editor_overlay::{EditorOverlay, EditorOverlayLayout, OverlayBindingToken};
use super::{ModalKeyResult, ModalTouchResult};
use crate::app::keymap::KeyDecision;
use crate::app::menu::TouchOutcome;
use crate::app::{
    AutoRubyCommitPolicy, CommitImeOptions, RefreshMode, WriterApp, READ_ONLY_NOTICE,
};
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::lexicon::{CompositeLexicon, LexiconQuery};
use crate::ui::{
    render_lexicon_overlay, LexiconCandidateBadge, LexiconCandidateView, LexiconEntryView,
    LexiconOverlayView, LexiconTouchAction,
};
use crate::writer::inline_text::{
    classify_cluster, extract_lookup_target, is_plain_cluster, project_paragraph_with_mode,
    InlineRun, ProjectedParagraph,
};
use crate::writer::WriterDocumentBuffer;
use std::ops::Range;

const MAX_LONGEST_MATCH_CLUSTERS: usize = 8;
const MAX_DEFINITIONS: usize = 3;
const MAX_CANDIDATES: usize = 9;

use crate::locale::active::{
    NOTICE_LEXICON_DRAFT_FOCUS_REPLACE as NOTICE_DRAFT_FOCUS_REPLACE,
    NOTICE_LEXICON_MULTI_PARA as NOTICE_MULTI_PARA, NOTICE_LEXICON_NO_TARGET as NOTICE_NO_TARGET,
    NOTICE_LEXICON_STALE_BINDING as NOTICE_STALE_BINDING,
};

/// Source classification of a replacement candidate inside [`LexiconOverlayState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexiconCandidateKind {
    Synonym,
    Homophone,
}

impl LexiconCandidateKind {
    fn to_ui_badge(self) -> LexiconCandidateBadge {
        match self {
            Self::Synonym => LexiconCandidateBadge::Synonym,
            Self::Homophone => LexiconCandidateBadge::Homophone,
        }
    }
}

/// Concise dictionary entry summary displayed in the lookup card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconEntrySummary {
    pub headword: String,
    pub reading: String,
    pub brief_note: String,
    pub definition: String,
}

/// Selectable synonym or homophone replacement candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconCandidate {
    pub surface: String,
    pub kind: LexiconCandidateKind,
    pub note: String,
}

/// Runtime state for the offline dictionary / synonym / homophone lookup overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconOverlayState {
    pub binding: OverlayBindingToken,
    pub query_word: String,
    pub query_reading: Option<String>,
    pub read_only: bool,
    pub definitions: Vec<LexiconEntrySummary>,
    pub candidates: Vec<LexiconCandidate>,
    pub selected_index: usize,
}

struct ResolvedLexiconTarget {
    query_word: String,
    existing_ruby: Option<String>,
    doc_raw_range: Range<usize>,
}

fn first_note_for_surface(lexicon: &CompositeLexicon, surface: &str) -> Option<String> {
    for entry in lexicon.lookup_entries(surface) {
        if !entry.brief_note.trim().is_empty() {
            return Some(entry.brief_note);
        }
        if !entry.definition.trim().is_empty() {
            return Some(entry.definition);
        }
    }
    None
}

fn longest_dict_match_at_cursor(
    projected: &ProjectedParagraph<'_>,
    para_start: usize,
    rel_pos: usize,
    lexicon: &CompositeLexicon,
) -> Option<ResolvedLexiconTarget> {
    let clusters = projected.visible_clusters();
    if clusters.is_empty() {
        return None;
    }
    let stops = projected.editable_caret_stops();
    let stop_idx = stops
        .binary_search(&rel_pos)
        .unwrap_or_else(|i| i.min(clusters.len()));

    let mut anchors = Vec::with_capacity(2);
    if stop_idx < clusters.len()
        && is_plain_cluster(projected, clusters[stop_idx].raw_start)
        && classify_cluster(clusters[stop_idx].text).is_word()
    {
        anchors.push(stop_idx);
    }
    if stop_idx > 0
        && is_plain_cluster(projected, clusters[stop_idx - 1].raw_start)
        && classify_cluster(clusters[stop_idx - 1].text).is_word()
    {
        anchors.push(stop_idx - 1);
    }

    for anchor in anchors {
        let mut word_lo = anchor;
        while word_lo > 0
            && is_plain_cluster(projected, clusters[word_lo - 1].raw_start)
            && classify_cluster(clusters[word_lo - 1].text).is_word()
        {
            word_lo -= 1;
        }
        let mut word_hi = anchor + 1;
        while word_hi < clusters.len()
            && is_plain_cluster(projected, clusters[word_hi].raw_start)
            && classify_cluster(clusters[word_hi].text).is_word()
        {
            word_hi += 1;
        }

        let max_len = MAX_LONGEST_MATCH_CLUSTERS.min(word_hi - word_lo);
        for len in (1..=max_len).rev() {
            let lo_start = anchor.saturating_sub(len - 1).max(word_lo);
            let hi_start = anchor.min(word_hi - len);
            for start in lo_start..=hi_start {
                let mut cand = String::new();
                for cluster in &clusters[start..start + len] {
                    cand.push_str(cluster.text);
                }
                if !lexicon.lookup_entries(&cand).is_empty()
                    || !lexicon.lookup_synonyms(&cand).is_empty()
                {
                    let raw_start = projected.caret_before_cluster(clusters[start].raw_start);
                    let raw_end = projected.caret_after_cluster(clusters[start + len - 1].raw_end);
                    return Some(ResolvedLexiconTarget {
                        query_word: cand,
                        existing_ruby: None,
                        doc_raw_range: (para_start + raw_start)..(para_start + raw_end),
                    });
                }
            }
        }
    }
    None
}

fn resolve_lexicon_target_in_doc(
    buf: &WriterDocumentBuffer,
    lexicon: &CompositeLexicon,
) -> Result<ResolvedLexiconTarget, &'static str> {
    if let Some((sel_start, sel_end)) = buf.selection_range() {
        if sel_start < sel_end {
            let start_para = buf.paragraph_tree().para_idx_at_byte(sel_start);
            let end_para = buf
                .paragraph_tree()
                .para_idx_at_byte(sel_end.saturating_sub(1));
            let (para_start, body_end, _) = buf.paragraph_raw_bounds_at(sel_start);
            if start_para != end_para || sel_end > body_end {
                return Err(NOTICE_MULTI_PARA);
            }
            let body = buf.slice_cow(para_start..body_end);
            let projected = project_paragraph_with_mode(&body, buf.projection_mode());
            let rel_cursor = buf.cursor().saturating_sub(para_start);
            let rel_sel = (sel_start - para_start)..(sel_end - para_start);
            let Some(target) = extract_lookup_target(&projected, rel_cursor, Some(rel_sel)) else {
                return Err(NOTICE_NO_TARGET);
            };
            if target.visible_text.trim().is_empty() {
                return Err(NOTICE_NO_TARGET);
            }
            return Ok(ResolvedLexiconTarget {
                query_word: target.visible_text,
                existing_ruby: target.existing_ruby,
                doc_raw_range: (para_start + target.raw_range.start)
                    ..(para_start + target.raw_range.end),
            });
        }
    }

    let cursor = buf.snap_to_editable_position_at(buf.cursor());
    let (para_start, body_end, _) = buf.paragraph_raw_bounds_at(cursor);
    if para_start == body_end {
        return Err(NOTICE_NO_TARGET);
    }
    let rel_cursor = cursor.min(body_end).saturating_sub(para_start);
    let body = buf.slice_cow(para_start..body_end);
    let projected = project_paragraph_with_mode(&body, buf.projection_mode());
    let pos = projected.snap_raw_offset_to_editable(rel_cursor);

    // 1. Cursor inside or touching an existing Ruby span.
    if let Some(InlineRun::Ruby {
        raw_range,
        base_range,
        ruby_range,
    }) = projected.ruby_run_at(pos)
    {
        return Ok(ResolvedLexiconTarget {
            query_word: body[base_range.clone()].to_string(),
            existing_ruby: Some(body[ruby_range.clone()].to_string()),
            doc_raw_range: (para_start + raw_range.start)..(para_start + raw_range.end),
        });
    }

    // 2. Dictionary-guided longest match covering the cluster at or before cursor.
    if let Some(matched) = longest_dict_match_at_cursor(&projected, para_start, pos, lexicon) {
        return Ok(matched);
    }

    // 3. Fallback to `extract_lookup_target` visible word class run.
    let Some(target) = extract_lookup_target(&projected, rel_cursor, None) else {
        return Err(NOTICE_NO_TARGET);
    };
    if target.visible_text.trim().is_empty() {
        return Err(NOTICE_NO_TARGET);
    }
    Ok(ResolvedLexiconTarget {
        query_word: target.visible_text,
        existing_ruby: target.existing_ruby,
        doc_raw_range: (para_start + target.raw_range.start)..(para_start + target.raw_range.end),
    })
}

pub(super) fn build_lexicon_overlay_state(
    binding: OverlayBindingToken,
    query_word: String,
    existing_ruby: Option<String>,
    read_only: bool,
    lexicon: &CompositeLexicon,
) -> LexiconOverlayState {
    let entries = lexicon.lookup_entries(&query_word);
    let mut definitions = Vec::with_capacity(entries.len().min(MAX_DEFINITIONS));
    for entry in &entries {
        if definitions.len() >= MAX_DEFINITIONS {
            break;
        }
        let dup = definitions.iter().any(|d: &LexiconEntrySummary| {
            d.reading == entry.reading
                && d.brief_note == entry.brief_note
                && d.definition == entry.definition
        });
        if !dup {
            definitions.push(LexiconEntrySummary {
                headword: entry.headword.clone(),
                reading: entry.reading.clone(),
                brief_note: entry.brief_note.clone(),
                definition: entry.definition.clone(),
            });
        }
    }

    let cleaned_ruby = existing_ruby.filter(|r| !r.trim().is_empty());
    let query_reading = cleaned_ruby.clone().or_else(|| {
        entries
            .first()
            .map(|e| e.reading.clone())
            .filter(|r| !r.trim().is_empty())
    });

    let mut seen_surfaces = vec![query_word.clone()];
    let mut candidates = Vec::new();

    // 1. Synonyms first.
    for group in lexicon.lookup_synonyms(&query_word) {
        for member in group.members {
            if candidates.len() >= MAX_CANDIDATES {
                break;
            }
            if member.trim().is_empty() || seen_surfaces.iter().any(|s| s == &member) {
                continue;
            }
            let note =
                first_note_for_surface(lexicon, &member).unwrap_or_else(|| group.label.clone());
            seen_surfaces.push(member.clone());
            candidates.push(LexiconCandidate {
                surface: member,
                kind: LexiconCandidateKind::Synonym,
                note,
            });
        }
    }

    // 2. Homophones from existing ruby reading and/or dictionary entry readings.
    let mut readings = Vec::new();
    if let Some(ruby) = cleaned_ruby {
        readings.push(ruby);
    }
    for entry in &entries {
        if !entry.reading.trim().is_empty() && !readings.iter().any(|r| r == &entry.reading) {
            readings.push(entry.reading.clone());
        }
    }
    for reading in readings {
        if candidates.len() >= MAX_CANDIDATES {
            break;
        }
        for entry in lexicon.lookup_by_reading(&reading) {
            if candidates.len() >= MAX_CANDIDATES {
                break;
            }
            if entry.headword.trim().is_empty()
                || seen_surfaces.iter().any(|s| s == &entry.headword)
            {
                continue;
            }
            let note = if !entry.brief_note.trim().is_empty() {
                entry.brief_note
            } else {
                entry.definition
            };
            seen_surfaces.push(entry.headword.clone());
            candidates.push(LexiconCandidate {
                surface: entry.headword,
                kind: LexiconCandidateKind::Homophone,
                note,
            });
        }
    }

    LexiconOverlayState {
        binding,
        query_word,
        query_reading,
        read_only,
        definitions,
        candidates,
        selected_index: 0,
    }
}

impl WriterApp {
    /// Opens the dictionary/synonym lookup overlay for the current selection
    /// or word at the caret (bound to `Ctrl+T` in `InputContext::Editor`).
    pub fn open_lexicon_from_cursor(&mut self) -> RefreshMode {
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

        let target = match resolve_lexicon_target_in_doc(self.doc_buffer(), self.lexicon()) {
            Ok(target) => target,
            Err(notice) => {
                self.set_notice(notice);
                return RefreshMode::QualityGc16;
            }
        };

        let token = self.capture_binding_token(target.doc_raw_range);
        if self.validate_binding_token(&token, false).is_err() {
            self.set_notice(NOTICE_NO_TARGET);
            return RefreshMode::QualityGc16;
        }

        let overlay_read_only = read_only || self.config().draft_focus_mode;
        let state = build_lexicon_overlay_state(
            token,
            target.query_word,
            target.existing_ruby,
            overlay_read_only,
            self.lexicon(),
        );
        self.editor_overlay = Some(EditorOverlay::Lexicon(state));
        RefreshMode::ForceFull
    }
}

fn digit_index(key: KeyCode) -> Option<usize> {
    Some(match key {
        KeyCode::Num1 => 0,
        KeyCode::Num2 => 1,
        KeyCode::Num3 => 2,
        KeyCode::Num4 => 3,
        KeyCode::Num5 => 4,
        KeyCode::Num6 => 5,
        KeyCode::Num7 => 6,
        KeyCode::Num8 => 7,
        KeyCode::Num9 => 8,
        _ => return None,
    })
}

pub(super) fn handle_lexicon_key(app: &mut WriterApp, stroke: HardwareKeyStroke) -> ModalKeyResult {
    if stroke.ctrl || stroke.alt {
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::None,
            decision: KeyDecision::Ignore,
        };
    }

    if !stroke.shift && stroke.key == KeyCode::Escape {
        let _ = app.close_editor_overlay_inner();
        return ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Ignore,
        };
    }

    let move_delta = match (stroke.shift, stroke.key) {
        (false, KeyCode::Up | KeyCode::Left) | (true, KeyCode::Tab) => Some(-1isize),
        (false, KeyCode::Down | KeyCode::Right | KeyCode::Tab) => Some(1isize),
        _ => None,
    };
    if let Some(delta) = move_delta {
        let changed = match app.editor_overlay.as_mut() {
            Some(EditorOverlay::Lexicon(state)) if state.candidates.len() > 1 => {
                let count = state.candidates.len() as isize;
                let cur = state.selected_index.min(state.candidates.len() - 1) as isize;
                state.selected_index = (cur + delta).rem_euclid(count) as usize;
                true
            }
            _ => false,
        };
        return ModalKeyResult::Consumed {
            refresh: if changed {
                RefreshMode::QualityGc16
            } else {
                RefreshMode::None
            },
            decision: KeyDecision::Ignore,
        };
    }

    if !stroke.shift {
        if let Some(idx) = digit_index(stroke.key) {
            let (in_range, read_only) = match app.editor_overlay.as_mut() {
                Some(EditorOverlay::Lexicon(state)) if idx < state.candidates.len() => {
                    state.selected_index = idx;
                    (true, state.read_only)
                }
                _ => (false, false),
            };
            if !in_range {
                return ModalKeyResult::Consumed {
                    refresh: RefreshMode::None,
                    decision: KeyDecision::Ignore,
                };
            }
            if read_only {
                let notice = if app.config().draft_focus_mode {
                    NOTICE_DRAFT_FOCUS_REPLACE
                } else {
                    READ_ONLY_NOTICE
                };
                app.set_notice(notice);
                return ModalKeyResult::Consumed {
                    refresh: RefreshMode::QualityGc16,
                    decision: KeyDecision::Ignore,
                };
            }
            return apply_selected_lexicon_candidate(app);
        }

        if stroke.key == KeyCode::Enter {
            return apply_selected_lexicon_candidate(app);
        }
    }

    ModalKeyResult::Consumed {
        refresh: RefreshMode::None,
        decision: KeyDecision::Ignore,
    }
}

fn apply_selected_lexicon_candidate(app: &mut WriterApp) -> ModalKeyResult {
    let (binding, replacement, read_only) = match app.editor_overlay.as_ref() {
        Some(EditorOverlay::Lexicon(state)) => {
            let Some(cand) = state.candidates.get(state.selected_index) else {
                return ModalKeyResult::Consumed {
                    refresh: RefreshMode::None,
                    decision: KeyDecision::Ignore,
                };
            };
            (state.binding.clone(), cand.surface.clone(), state.read_only)
        }
        _ => {
            return ModalKeyResult::Consumed {
                refresh: RefreshMode::None,
                decision: KeyDecision::Ignore,
            };
        }
    };

    if read_only {
        let notice = if app.config().draft_focus_mode {
            NOTICE_DRAFT_FOCUS_REPLACE
        } else {
            READ_ONLY_NOTICE
        };
        app.set_notice(notice);
        return ModalKeyResult::Consumed {
            refresh: RefreshMode::QualityGc16,
            decision: KeyDecision::Ignore,
        };
    }

    if app.validate_binding_token(&binding, true).is_err() {
        let _ = app.close_editor_overlay_inner();
        app.set_notice(NOTICE_STALE_BINDING);
        return ModalKeyResult::CloseOnly {
            refresh: RefreshMode::ForceFull,
            decision: KeyDecision::Ignore,
        };
    }

    let refresh =
        app.apply_overlay_atomic_replacement(&binding, &replacement, NOTICE_STALE_BINDING);
    ModalKeyResult::CloseOnly {
        refresh,
        decision: KeyDecision::Ignore,
    }
}

pub(super) fn handle_lexicon_touch(app: &mut WriterApp, lx: f32, ly: f32) -> ModalTouchResult {
    let Some(action) = app
        .last_lexicon_layout()
        .map(|layout| layout.hit_test(lx, ly))
    else {
        return ModalTouchResult::Outside {
            outcome: TouchOutcome::None,
            refresh: RefreshMode::None,
        };
    };

    #[deny(clippy::wildcard_enum_match_arm)]
    match action {
        LexiconTouchAction::Close | LexiconTouchAction::OutsideCard => {
            let _ = app.close_editor_overlay_inner();
            ModalTouchResult::Closed {
                outcome: TouchOutcome::LexiconOverlay(action),
                refresh: RefreshMode::ForceFull,
            }
        }
        LexiconTouchAction::CardBackground => ModalTouchResult::Outside {
            outcome: TouchOutcome::LexiconOverlay(action),
            refresh: RefreshMode::None,
        },
        LexiconTouchAction::SelectCandidate(idx) => {
            let (in_range, read_only) = match app.editor_overlay.as_mut() {
                Some(EditorOverlay::Lexicon(state)) if idx < state.candidates.len() => {
                    state.selected_index = idx;
                    (true, state.read_only)
                }
                _ => (false, false),
            };
            if !in_range {
                return ModalTouchResult::Outside {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh: RefreshMode::None,
                };
            }
            if read_only {
                let notice = if app.config().draft_focus_mode {
                    NOTICE_DRAFT_FOCUS_REPLACE
                } else {
                    READ_ONLY_NOTICE
                };
                app.set_notice(notice);
                return ModalTouchResult::Consumed {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh: RefreshMode::QualityGc16,
                };
            }
            #[deny(clippy::wildcard_enum_match_arm)]
            match apply_selected_lexicon_candidate(app) {
                ModalKeyResult::Consumed { refresh, .. } => ModalTouchResult::Consumed {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh,
                },
                ModalKeyResult::CloseOnly { refresh, .. } => ModalTouchResult::Closed {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh,
                },
                ModalKeyResult::CloseAndForward => ModalTouchResult::Closed {
                    outcome: TouchOutcome::LexiconOverlay(action),
                    refresh: RefreshMode::ForceFull,
                },
            }
        }
    }
}

pub(super) fn render_lexicon_overlay_surface(app: &mut WriterApp) {
    let Some(EditorOverlay::Lexicon(state)) = app.editor_overlay.as_ref().cloned() else {
        app.last_editor_overlay_layout = None;
        return;
    };
    let entries: Vec<LexiconEntryView<'_>> = state
        .definitions
        .iter()
        .map(|entry| LexiconEntryView {
            reading: &entry.reading,
            brief_note: &entry.brief_note,
            definition: &entry.definition,
        })
        .collect();
    let candidates: Vec<LexiconCandidateView<'_>> = state
        .candidates
        .iter()
        .map(|cand| LexiconCandidateView {
            surface: &cand.surface,
            badge: cand.kind.to_ui_badge(),
            note: &cand.note,
        })
        .collect();
    let view = LexiconOverlayView {
        query_word: &state.query_word,
        query_reading: state.query_reading.as_deref(),
        read_only: state.read_only,
        entries: &entries,
        candidates: &candidates,
        selected_index: state.selected_index,
    };
    let layout = render_lexicon_overlay(app.display.logical_canvas_mut(), &mut app.fonts, &view);
    app.last_editor_overlay_layout = Some(EditorOverlayLayout::Lexicon(layout));
}
