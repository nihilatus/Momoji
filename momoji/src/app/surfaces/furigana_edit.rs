//! App-side Isolated Furigana (Ruby) Editing Overlay (`Ctrl+J` / `FuriganaEdit`).
//!
//! Handles smart Japanese-writer target selection (selection with markup
//! stripping, existing Ruby pre-fill with inner/end/start priority, contiguous
//! Kanji + `々`/`ヶ`/`ヵ` auto-target, `WordCharClass` fallback), atomic
//! single-step Ruby commit/unwrap with `OverlayBindingToken` validation,
//! keyboard/touch handling, and pure view-model rendering with docked
//! `CandidateBar` support.

use super::editor_overlay::{EditorOverlay, OverlayBindingToken};
use super::{ModalKeyResult, ModalTouchResult};
use crate::app::keyboard::CommitImeOptions;
use crate::app::keymap::KeyDecision;
use crate::app::menu::TouchOutcome;
use crate::app::{RefreshMode, WriterApp};
use crate::ime::ImePhase;
use crate::kernel::{HardwareKeyStroke, KeyCode};
use crate::ui::{render_furigana_overlay, FuriganaOverlayView, FuriganaTouchAction};
use crate::writer::buffer::DocumentEditKind;
use crate::writer::cjk_rules::{
    grapheme_count, next_cluster_end, prev_cluster_start, snap_to_cluster_boundary,
};
use crate::writer::inline_text::{
    classify_cluster, extract_lookup_target, format_ruby_span, plan_replacement,
    project_paragraph_with_mode, InlineRun, ProjectedParagraph,
};
use crate::writer::WriterDocumentBuffer;
use std::ops::Range;

const MAX_RUBY_BASE_GRAPHEMES: usize = 32;

const NOTICE_DRAFT_FOCUS: &str = "集中打稿モード中はルビ編集できません";
const NOTICE_READ_ONLY: &str = "読取専用のためルビ編集できません";
const NOTICE_MULTI_PARA: &str = "ルビ編集は単一段落内で選択してください";
const NOTICE_NO_TARGET: &str = "ルビを付ける対象が見つかりません";
const NOTICE_TOO_LONG: &str = "ルビ対象は32文字以内にしてください";
const NOTICE_FORBIDDEN_BASE: &str = "ルビ記号を含む範囲は対象にできません";
const NOTICE_STALE_BINDING: &str = "本文が変更されたためルビ編集を中止しました";

struct ResolvedFuriganaTarget {
    base_text: String,
    existing_ruby: Option<String>,
    doc_raw_range: Range<usize>,
}

fn contains_forbidden_ruby_char(text: &str) -> bool {
    text.contains(['\n', '\r', '｜', '《', '》'])
}

fn is_kanji_char(ch: char) -> bool {
    let cp = ch as u32;
    (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x20000..=0x2EBEF).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
}

fn is_kanji_cluster(cluster: &str) -> bool {
    cluster.chars().next().is_some_and(is_kanji_char)
}

fn is_kanji_extender_cluster(cluster: &str) -> bool {
    cluster
        .chars()
        .next()
        .is_some_and(|ch| matches!(ch, '々' | 'ヶ' | 'ヵ'))
}

fn is_kanji_or_extender(cluster: &str) -> bool {
    is_kanji_cluster(cluster) || is_kanji_extender_cluster(cluster)
}

fn is_plain_cluster(projected: &ProjectedParagraph<'_>, raw_start: usize) -> bool {
    for run in projected.runs() {
        if let InlineRun::Ruby { base_range, .. } = run {
            if raw_start >= base_range.start && raw_start < base_range.end {
                return false;
            }
        }
    }
    true
}

/// Finds an existing `InlineRun::Ruby` containing or touching `pos` with
/// furigana-editor priority:
/// 1. strictly inside base (then strictly inside raw span),
/// 2. preceding Ruby ending at cursor (`r.end == pos`),
/// 3. following Ruby starting at cursor (`r.start == pos`).
fn find_ruby_run_for_furigana<'a>(
    projected: &'a ProjectedParagraph<'_>,
    pos: usize,
) -> Option<&'a InlineRun> {
    let mut inside_raw = None;
    let mut ending = None;
    let mut starting = None;
    for run in projected.runs() {
        if let InlineRun::Ruby {
            raw_range,
            base_range,
            ..
        } = run
        {
            if base_range.start < pos && pos < base_range.end {
                return Some(run);
            }
            if raw_range.start < pos && pos < raw_range.end && inside_raw.is_none() {
                inside_raw = Some(run);
            }
            if raw_range.end == pos && ending.is_none() {
                ending = Some(run);
            }
            if raw_range.start == pos && starting.is_none() {
                starting = Some(run);
            }
        }
    }
    inside_raw.or(ending).or(starting)
}

fn validate_base_text(base_text: &str) -> Result<(), &'static str> {
    if base_text.trim().is_empty() {
        return Err(NOTICE_NO_TARGET);
    }
    if contains_forbidden_ruby_char(base_text) {
        return Err(NOTICE_FORBIDDEN_BASE);
    }
    if grapheme_count(base_text) > MAX_RUBY_BASE_GRAPHEMES {
        return Err(NOTICE_TOO_LONG);
    }
    Ok(())
}

fn plain_kanji_run_at_cursor(
    projected: &ProjectedParagraph<'_>,
    para_start: usize,
    pos: usize,
) -> Option<ResolvedFuriganaTarget> {
    let clusters = projected.visible_clusters();
    if clusters.is_empty() {
        return None;
    }
    let stops = projected.editable_caret_stops();
    let stop_idx = stops
        .binary_search(&pos)
        .unwrap_or_else(|i| i.min(clusters.len()));

    let mut anchors = Vec::with_capacity(2);
    if stop_idx > 0 {
        anchors.push(stop_idx - 1);
    }
    if stop_idx < clusters.len() {
        anchors.push(stop_idx);
    }

    for anchor in anchors {
        if !is_plain_cluster(projected, clusters[anchor].raw_start)
            || !is_kanji_or_extender(clusters[anchor].text)
        {
            continue;
        }
        let mut lo = anchor;
        while lo > 0
            && is_plain_cluster(projected, clusters[lo - 1].raw_start)
            && is_kanji_or_extender(clusters[lo - 1].text)
        {
            lo -= 1;
        }
        let mut hi = anchor;
        while hi + 1 < clusters.len()
            && is_plain_cluster(projected, clusters[hi + 1].raw_start)
            && is_kanji_or_extender(clusters[hi + 1].text)
        {
            hi += 1;
        }
        let has_kanji = clusters[lo..=hi].iter().any(|c| is_kanji_cluster(c.text));
        if !has_kanji {
            continue;
        }
        let rel_range = clusters[lo].raw_start..clusters[hi].raw_end;
        let base_text = projected.raw_text()[rel_range.clone()].to_string();
        return Some(ResolvedFuriganaTarget {
            base_text,
            existing_ruby: None,
            doc_raw_range: (para_start + rel_range.start)..(para_start + rel_range.end),
        });
    }
    None
}

fn resolve_furigana_target_in_doc(
    buf: &WriterDocumentBuffer,
) -> Result<ResolvedFuriganaTarget, &'static str> {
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
            validate_base_text(&target.visible_text)?;
            return Ok(ResolvedFuriganaTarget {
                base_text: target.visible_text,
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

    // 1. Existing Ruby span (inner base > preceding end > following start).
    if let Some(InlineRun::Ruby {
        raw_range,
        base_range,
        ruby_range,
    }) = find_ruby_run_for_furigana(&projected, pos)
    {
        let base_text = body[base_range.clone()].to_string();
        validate_base_text(&base_text)?;
        return Ok(ResolvedFuriganaTarget {
            base_text,
            existing_ruby: Some(body[ruby_range.clone()].to_string()),
            doc_raw_range: (para_start + raw_range.start)..(para_start + raw_range.end),
        });
    }

    // 2. Contiguous Kanji run (including adjacent `々`/`ヶ`/`ヵ`).
    if let Some(kanji) = plain_kanji_run_at_cursor(&projected, para_start, pos) {
        validate_base_text(&kanji.base_text)?;
        return Ok(kanji);
    }

    // 3. Fallback to contiguous `WordCharClass` word run (non-whitespace).
    let Some(target) = extract_lookup_target(&projected, rel_cursor, None) else {
        return Err(NOTICE_NO_TARGET);
    };
    if !target
        .visible_text
        .chars()
        .next()
        .is_some_and(|_| classify_cluster(&target.visible_text).is_word())
    {
        return Err(NOTICE_NO_TARGET);
    }
    validate_base_text(&target.visible_text)?;
    Ok(ResolvedFuriganaTarget {
        base_text: target.visible_text,
        existing_ruby: target.existing_ruby,
        doc_raw_range: (para_start + target.raw_range.start)..(para_start + target.raw_range.end),
    })
}

fn apply_furigana_replacement(
    app: &mut WriterApp,
    binding: &OverlayBindingToken,
    replacement: &str,
) -> RefreshMode {
    let plan = {
        let buf = app.doc_buffer();
        let start_para = buf
            .paragraph_tree()
            .para_idx_at_byte(binding.raw_range.start);
        let end_para = buf
            .paragraph_tree()
            .para_idx_at_byte(binding.raw_range.end.saturating_sub(1));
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
        let _ = app.close_editor_overlay_inner();
        app.set_notice(NOTICE_STALE_BINDING);
        return RefreshMode::ForceFull;
    };

    // Skip mutation if the resulting raw text is identical (no undo pollution, no doc_dirty).
    let unchanged = app.doc_buffer().slice_cow(plan.raw_span.clone()) == plan.replacement;
    if !unchanged {
        let changed = app.doc_buffer_mut().replace_range(
            plan.raw_span.start,
            plan.raw_span.end,
            &plan.replacement,
            Some(plan.post_cursor),
            None,
            DocumentEditKind::Atomic,
        );
        if changed {
            app.mark_doc_dirty();
            app.clear_phantom_gap();
            app.workspace.sync_active_pane_from_buffer();
            app.workspace.sync_inactive_pane_with_document();
            app.viewport_mut().reset_to_cursor();
            app.sync_split_diff_other_viewport();
        }
    }
    let _ = app.close_editor_overlay_inner();
    RefreshMode::ForceFull
}

impl WriterApp {
    /// Opens the isolated furigana (Ruby) editor for the current selection,
    /// existing Ruby span, or plain word/Kanji run (bound to `Ctrl+J`).
    pub fn open_furigana_edit_from_cursor(&mut self) -> RefreshMode {
        if self.config().draft_focus_mode {
            self.set_notice(NOTICE_DRAFT_FOCUS);
            return RefreshMode::QualityGc16;
        }
        if self.active_document().is_read_only() {
            self.set_notice(NOTICE_READ_ONLY);
            return RefreshMode::QualityGc16;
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

        let target = match resolve_furigana_target_in_doc(self.doc_buffer()) {
            Ok(target) => target,
            Err(notice) => {
                self.set_notice(notice);
                return RefreshMode::QualityGc16;
            }
        };
        let had_existing_ruby = target.existing_ruby.is_some();
        let initial_reading = target.existing_ruby.unwrap_or_default();
        match self.open_furigana_edit_inner(
            target.doc_raw_range,
            target.base_text,
            initial_reading,
            had_existing_ruby,
        ) {
            Ok(refresh) => refresh,
            Err(_) => {
                self.set_notice(NOTICE_NO_TARGET);
                RefreshMode::QualityGc16
            }
        }
    }

    /// Commits the current `FuriganaEdit` reading (wrapping as `｜base《reading》`,
    /// unwrapping to plain `base` if empty on an existing Ruby, or no-op closing).
    pub fn commit_furigana_edit(&mut self) -> RefreshMode {
        if !matches!(self.editor_overlay, Some(EditorOverlay::FuriganaEdit(_))) {
            return RefreshMode::None;
        }
        if self.ime.phase() != ImePhase::Idle {
            let flushed = self.ime.flush_and_commit_all();
            self.last_candidate_bar = None;
            if !flushed.is_empty() {
                let _ = self.insert_ruby_text_into_overlay(&flushed, 0);
            }
        }
        let Some(EditorOverlay::FuriganaEdit(state)) = self.editor_overlay.as_ref() else {
            return RefreshMode::None;
        };
        let binding = state.binding.clone();
        let base_text = state.base_text.clone();
        let reading_trimmed = state.reading_input.trim().to_string();
        let had_existing_ruby = state.had_existing_ruby;

        if self.validate_binding_token(&binding, true).is_err() {
            let _ = self.close_editor_overlay_inner();
            self.set_notice(NOTICE_STALE_BINDING);
            return RefreshMode::ForceFull;
        }
        if reading_trimmed.is_empty() {
            if !had_existing_ruby {
                let _ = self.close_editor_overlay_inner();
                return RefreshMode::ForceFull;
            }
            return apply_furigana_replacement(self, &binding, &base_text);
        }
        let Some(formatted) = format_ruby_span(&base_text, &reading_trimmed) else {
            let _ = self.close_editor_overlay_inner();
            self.set_notice(NOTICE_FORBIDDEN_BASE);
            return RefreshMode::ForceFull;
        };
        apply_furigana_replacement(self, &binding, &formatted)
    }

    /// Unwraps an existing Ruby span back to plain `base_text` (or closes
    /// cleanly with zero mutation if no Ruby existed).
    pub fn remove_furigana_edit(&mut self) -> RefreshMode {
        let Some(EditorOverlay::FuriganaEdit(state)) = self.editor_overlay.as_ref() else {
            return RefreshMode::None;
        };
        let binding = state.binding.clone();
        let base_text = state.base_text.clone();
        let had_existing_ruby = state.had_existing_ruby;

        if self.validate_binding_token(&binding, true).is_err() {
            let _ = self.close_editor_overlay_inner();
            self.set_notice(NOTICE_STALE_BINDING);
            return RefreshMode::ForceFull;
        }
        if !had_existing_ruby {
            let _ = self.close_editor_overlay_inner();
            return RefreshMode::ForceFull;
        }
        apply_furigana_replacement(self, &binding, &base_text)
    }
}

pub(super) fn handle_furigana_key(
    app: &mut WriterApp,
    stroke: HardwareKeyStroke,
) -> ModalKeyResult {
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
            KeyCode::Enter if !stroke.shift => {
                let refresh = app.commit_furigana_edit();
                return ModalKeyResult::CloseOnly {
                    refresh,
                    decision: KeyDecision::Ignore,
                };
            }
            KeyCode::Enter | KeyCode::Tab => {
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

pub(super) fn handle_furigana_touch(app: &mut WriterApp, lx: f32, ly: f32) -> ModalTouchResult {
    // 1. Candidate bar takes priority so touch candidate taps commit into `reading_input`.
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

    // 2. Card buttons / outside dismiss (never falls through to panes/outline).
    let Some(action) = app
        .last_furigana_layout
        .as_ref()
        .map(|layout| layout.hit_test(lx, ly))
    else {
        return ModalTouchResult::Outside {
            outcome: TouchOutcome::None,
            refresh: RefreshMode::None,
        };
    };

    #[deny(clippy::wildcard_enum_match_arm)]
    match action {
        FuriganaTouchAction::Confirm => {
            let refresh = app.commit_furigana_edit();
            ModalTouchResult::Closed {
                outcome: TouchOutcome::FuriganaOverlay(action),
                refresh,
            }
        }
        FuriganaTouchAction::Remove => {
            let refresh = app.remove_furigana_edit();
            ModalTouchResult::Closed {
                outcome: TouchOutcome::FuriganaOverlay(action),
                refresh,
            }
        }
        FuriganaTouchAction::Cancel | FuriganaTouchAction::OutsideCard => {
            let _ = app.close_editor_overlay_inner();
            ModalTouchResult::Closed {
                outcome: TouchOutcome::FuriganaOverlay(action),
                refresh: RefreshMode::ForceFull,
            }
        }
        FuriganaTouchAction::CardBackground => ModalTouchResult::Outside {
            outcome: TouchOutcome::FuriganaOverlay(action),
            refresh: RefreshMode::None,
        },
    }
}

pub(super) fn render_furigana_overlay_surface(app: &mut WriterApp) {
    let Some(EditorOverlay::FuriganaEdit(state)) = app.editor_overlay.as_ref() else {
        app.last_furigana_layout = None;
        return;
    };
    let cursor = snap_to_cluster_boundary(&state.reading_input, state.reading_cursor);
    let base_text = state.base_text.clone();
    let reading_before = state.reading_input[..cursor].to_string();
    let reading_after = state.reading_input[cursor..].to_string();
    let ime_mode_label = state.ruby_ime_prefs.mode_badge();
    let had_existing_ruby = state.had_existing_ruby;
    let ime_state = app.ime.render_state();

    let view = FuriganaOverlayView {
        base_text: &base_text,
        reading_before_cursor: &reading_before,
        reading_after_cursor: &reading_after,
        ime_state: &ime_state,
        ime_mode_label,
        had_existing_ruby,
    };
    let layout = render_furigana_overlay(app.display.logical_canvas_mut(), &mut app.fonts, &view);
    app.last_furigana_layout = Some(layout);

    // Draw `CandidateBar` docked cleanly below the card so it is never obscured.
    app.render_ruby_candidate_bar();
}
