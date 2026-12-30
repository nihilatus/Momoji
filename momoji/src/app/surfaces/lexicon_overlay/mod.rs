//! App-side Dual-Tab Dictionary / Homophone / Synonym Lookup Overlay (`LexiconOverlay`).
//!
//! Handles smart markup-safe word extraction (selection, Ruby span,
//! dictionary-guided longest match, `extract_lookup_target` fallback),
//! query assembly over [`CompositeLexicon`], dual-tab state (`Dictionary` /
//! `Thesaurus`), multi-group switching, and pure view-model rendering via
//! `crate::ui::render_lexicon_overlay`.

mod input;

pub(super) use input::{handle_lexicon_key, handle_lexicon_touch};

use super::editor_overlay::{EditorOverlay, EditorOverlayLayout, OverlayBindingToken};
use crate::app::{AutoRubyCommitPolicy, CommitImeOptions, RefreshMode, WriterApp};
use crate::lexicon::{CompositeLexicon, LexiconQuery};
use crate::ui::{
    render_lexicon_overlay, LexiconCandidateBadge, LexiconCandidateView, LexiconEntryView,
    LexiconOverlayView, LexiconSynonymGroupView, LexiconTab,
};
use crate::writer::inline_text::{
    classify_cluster, extract_lookup_target, is_plain_cluster, project_paragraph_with_mode,
    InlineRun, ProjectedParagraph,
};
use crate::writer::WriterDocumentBuffer;
use std::collections::HashSet;
use std::ops::Range;

const MAX_LONGEST_MATCH_CLUSTERS: usize = 8;
const MAX_DEFINITIONS: usize = 16;
const MAX_HOMOPHONE_CANDIDATES: usize = 16;

use crate::locale::active::{
    NOTICE_LEXICON_MULTI_PARA as NOTICE_MULTI_PARA, NOTICE_LEXICON_NO_TARGET as NOTICE_NO_TARGET,
};

/// Source classification of a replacement candidate inside [`LexiconOverlayState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LexiconCandidateKind {
    Synonym,
    Homophone,
}

impl LexiconCandidateKind {
    #[deny(clippy::wildcard_enum_match_arm)]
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
    pub reading: String,
    pub kind: LexiconCandidateKind,
    pub note: String,
}

/// One deduplicated synonym group with its selectable members and usage notes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconSynonymGroupState {
    pub label: String,
    pub usage_notes: String,
    pub candidates: Vec<LexiconCandidate>,
}

/// Runtime state for the dual-tab offline dictionary / synonym / homophone lookup overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LexiconOverlayState {
    pub binding: OverlayBindingToken,
    pub query_word: String,
    pub query_reading: Option<String>,
    pub read_only: bool,
    pub active_tab: LexiconTab,
    pub definitions: Vec<LexiconEntrySummary>,
    pub dict_scroll_line: usize,
    pub synonym_groups: Vec<LexiconSynonymGroupState>,
    pub active_group_index: usize,
    pub homophone_candidates: Vec<LexiconCandidate>,
    pub candidates: Vec<LexiconCandidate>,
    pub selected_index: usize,
    pub notes_scroll_line: usize,
    pub total_thesaurus_count: usize,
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

pub(super) fn rebuild_active_candidates(state: &mut LexiconOverlayState) {
    state.candidates.clear();
    let mut seen_surfaces: HashSet<String> = HashSet::new();
    if let Some(group) = state.synonym_groups.get(state.active_group_index) {
        for cand in &group.candidates {
            seen_surfaces.insert(cand.surface.clone());
            state.candidates.push(cand.clone());
        }
    }
    for homo in &state.homophone_candidates {
        if seen_surfaces.insert(homo.surface.clone()) {
            state.candidates.push(homo.clone());
        }
    }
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

    // 1. Collect all synonym groups (deduplicating members by (surface, reading)).
    let mut synonym_groups = Vec::new();
    for group in lexicon.lookup_synonyms(&query_word) {
        let mut seen_members: HashSet<(String, String)> = HashSet::new();
        let mut group_cands = Vec::new();
        for member in group.members {
            let surface = member.surface.trim().to_string();
            let reading = member.reading.trim().to_string();
            if surface.is_empty() || surface == query_word {
                continue;
            }
            if !seen_members.insert((surface.clone(), reading.clone())) {
                continue;
            }
            let note = if !member.usage.trim().is_empty() {
                member.usage
            } else {
                first_note_for_surface(lexicon, &surface).unwrap_or_else(|| group.label.clone())
            };
            group_cands.push(LexiconCandidate {
                surface,
                reading,
                kind: LexiconCandidateKind::Synonym,
                note,
            });
        }
        if !group_cands.is_empty()
            || !group.usage_notes.trim().is_empty()
            || !group.label.trim().is_empty()
        {
            synonym_groups.push(LexiconSynonymGroupState {
                label: group.label,
                usage_notes: group.usage_notes,
                candidates: group_cands,
            });
        }
    }

    // 2. Collect homophones from existing ruby reading and/or dictionary readings.
    let mut readings = Vec::new();
    if let Some(ruby) = cleaned_ruby {
        readings.push(ruby);
    }
    for entry in &entries {
        if !entry.reading.trim().is_empty() && !readings.iter().any(|r| r == &entry.reading) {
            readings.push(entry.reading.clone());
        }
    }
    let mut homophone_candidates = Vec::new();
    let mut seen_homophones: HashSet<String> = HashSet::new();
    seen_homophones.insert(query_word.clone());
    for reading in readings {
        if homophone_candidates.len() >= MAX_HOMOPHONE_CANDIDATES {
            break;
        }
        for entry in lexicon.lookup_by_reading(&reading) {
            if homophone_candidates.len() >= MAX_HOMOPHONE_CANDIDATES {
                break;
            }
            if entry.headword.trim().is_empty() || !seen_homophones.insert(entry.headword.clone()) {
                continue;
            }
            let note = if !entry.brief_note.trim().is_empty() {
                entry.brief_note
            } else {
                entry.definition
            };
            homophone_candidates.push(LexiconCandidate {
                surface: entry.headword,
                reading: String::new(),
                kind: LexiconCandidateKind::Homophone,
                note,
            });
        }
    }

    let mut unique_surfaces: HashSet<&str> = HashSet::new();
    for group in &synonym_groups {
        for cand in &group.candidates {
            unique_surfaces.insert(cand.surface.as_str());
        }
    }
    for cand in &homophone_candidates {
        unique_surfaces.insert(cand.surface.as_str());
    }
    let total_thesaurus_count = if !unique_surfaces.is_empty() {
        unique_surfaces.len()
    } else {
        synonym_groups.len()
    };

    let active_tab = if !definitions.is_empty() {
        LexiconTab::Dictionary
    } else if !synonym_groups.is_empty() || !homophone_candidates.is_empty() {
        LexiconTab::Thesaurus
    } else {
        LexiconTab::Dictionary
    };

    let mut state = LexiconOverlayState {
        binding,
        query_word,
        query_reading,
        read_only,
        active_tab,
        definitions,
        dict_scroll_line: 0,
        synonym_groups,
        active_group_index: 0,
        homophone_candidates,
        candidates: Vec::new(),
        selected_index: 0,
        notes_scroll_line: 0,
        total_thesaurus_count,
    };
    rebuild_active_candidates(&mut state);
    state
}

impl WriterApp {
    /// Opens the dual-tab dictionary/synonym lookup overlay for the current
    /// selection or word at the caret (bound to `Ctrl+T` / `F3`).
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
            reading: &cand.reading,
            badge: cand.kind.to_ui_badge(),
            note: &cand.note,
        })
        .collect();
    let active_group = state
        .synonym_groups
        .get(state.active_group_index)
        .map(|group| LexiconSynonymGroupView {
            index: state.active_group_index,
            total: state.synonym_groups.len(),
            label: &group.label,
            usage_notes: &group.usage_notes,
        });
    let view = LexiconOverlayView {
        query_word: &state.query_word,
        query_reading: state.query_reading.as_deref(),
        read_only: state.read_only,
        active_tab: state.active_tab,
        dict_entry_count: state.definitions.len(),
        thesaurus_candidate_count: state.total_thesaurus_count,
        entries: &entries,
        dict_scroll_line: state.dict_scroll_line,
        active_group,
        candidates: &candidates,
        selected_index: state.selected_index,
        notes_scroll_line: state.notes_scroll_line,
    };
    let layout = render_lexicon_overlay(app.display.logical_canvas_mut(), &mut app.fonts, &view);
    app.last_editor_overlay_layout = Some(EditorOverlayLayout::Lexicon(layout));
}
