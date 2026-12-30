use super::check;
use super::parse::{
    parse_direction, parse_exit_reason, parse_font_family, parse_ime_phase, parse_ime_target,
    parse_menu_tab, parse_orientation, parse_waveform,
};
use crate::sim::harness::{RecordedDrawCall, SimAssets, SimSession, NATIVE_H, NATIVE_W};
use momoji::app::EditorOverlay;
use momoji_test_support::replay::CheckpointManifestEntry;

pub(super) fn editor_overlay_matches(
    overlay: Option<&EditorOverlay>,
    label: &str,
) -> Result<bool, String> {
    match label {
        "None" => Ok(overlay.is_none()),
        "FuriganaEdit" => Ok(matches!(overlay, Some(EditorOverlay::FuriganaEdit(_)))),
        "Lexicon" => Ok(matches!(overlay, Some(EditorOverlay::Lexicon(_)))),
        "ZhuyinLookup" => Ok(matches!(overlay, Some(EditorOverlay::ZhuyinLookup(_)))),
        other => Err(format!("unknown editor_overlay label: {other:?}")),
    }
}

pub(super) fn verify_checkpoint_semantics(
    s: &SimSession,
    assets: &SimAssets,
    calls: &[RecordedDrawCall],
    cp: &CheckpointManifestEntry,
) -> Result<(), String> {
    if let Some(orient) = &cp.expect_orientation {
        let expected = parse_orientation(orient)?;
        check(
            s.app.config().orientation == expected,
            format!(
                "[{}] expected orientation {:?}, got {:?}",
                cp.checkpoint_id,
                expected,
                s.app.config().orientation
            ),
        )?;
        let (lw, lh) = s.logical_size();
        check(
            (lw, lh) == expected.logical_size(NATIVE_W, NATIVE_H),
            format!(
                "[{}] logical size mismatch for {:?}",
                cp.checkpoint_id, expected
            ),
        )?;
    }

    if let Some(dir) = &cp.expect_direction {
        let expected = parse_direction(dir)?;
        check(
            s.app.config().direction == expected,
            format!(
                "[{}] expected direction {:?}, got {:?}",
                cp.checkpoint_id,
                expected,
                s.app.config().direction
            ),
        )?;
    }

    let ime_st = s.app.ime().render_state();
    if let Some(phase) = &cp.expect_ime_phase {
        let expected = parse_ime_phase(phase)?;
        check(
            ime_st.phase == expected,
            format!(
                "[{}] expected IME phase {:?}, got {:?}",
                cp.checkpoint_id, expected, ime_st.phase
            ),
        )?;
    }

    let doc_text = s.app.doc_buffer().text();
    for needle in &cp.expect_text_contains {
        check(
            doc_text.contains(needle),
            format!(
                "[{}] doc_buffer missing {:?} in {:?}",
                cp.checkpoint_id, needle, doc_text
            ),
        )?;
    }

    for needle in &cp.expect_inline_contains {
        check(
            ime_st.inline_text.contains(needle),
            format!(
                "[{}] inline_text missing {:?} in {:?}",
                cp.checkpoint_id, needle, ime_st.inline_text
            ),
        )?;
    }

    if let Some(visible) = cp.expect_candidate_bar_visible {
        check(
            s.app.last_candidate_bar().is_some() == visible,
            format!(
                "[{}] expected candidate_bar_visible={}",
                cp.checkpoint_id, visible
            ),
        )?;
    }

    if let Some(min_slots) = cp.expect_candidate_slots_min {
        let bar = s
            .app
            .last_candidate_bar()
            .ok_or_else(|| format!("[{}] candidate bar layout missing", cp.checkpoint_id))?;
        check(
            bar.slots.len() >= min_slots,
            format!(
                "[{}] expected >= {} candidate slots, got {}",
                cp.checkpoint_id,
                min_slots,
                bar.slots.len()
            ),
        )?;
    }

    if let Some(note_present) = cp.expect_note_present {
        let bar = s
            .app
            .last_candidate_bar()
            .ok_or_else(|| format!("[{}] candidate bar layout missing", cp.checkpoint_id))?;
        check(
            bar.note_text.is_some() == note_present,
            format!(
                "[{}] expected candidate bar note_present={}",
                cp.checkpoint_id, note_present
            ),
        )?;
    }

    if let Some(expected_note) = &cp.expect_note_contains {
        let bar = s
            .app
            .last_candidate_bar()
            .ok_or_else(|| format!("[{}] candidate bar layout missing", cp.checkpoint_id))?;
        check(
            bar.note_text
                .as_deref()
                .is_some_and(|n| n.contains(expected_note)),
            format!(
                "[{}] expected note containing {:?}, got {:?}",
                cp.checkpoint_id, expected_note, bar.note_text
            ),
        )?;
    }

    if let Some(expected_cand) = &cp.expect_selected_candidate {
        check(
            ime_st
                .active_candidates
                .get(ime_st.selected_candidate_index)
                .is_some_and(|c| c.surface == *expected_cand),
            format!(
                "[{}] expected selected candidate {:?}, got {:?}",
                cp.checkpoint_id,
                expected_cand,
                ime_st
                    .active_candidates
                    .iter()
                    .map(|c| c.surface.as_str())
                    .collect::<Vec<_>>()
            ),
        )?;
    }

    if let Some(menu_open) = cp.expect_menu_open {
        check(
            s.app.menu_open() == menu_open,
            format!(
                "[{}] expected menu_open={}, got {}",
                cp.checkpoint_id,
                menu_open,
                s.app.menu_open()
            ),
        )?;
    }

    if let Some(tab) = &cp.expect_active_tab {
        let expected = parse_menu_tab(tab)?;
        check(
            s.app.active_tab() == expected,
            format!(
                "[{}] expected active_tab {:?}, got {:?}",
                cp.checkpoint_id,
                expected,
                s.app.active_tab()
            ),
        )?;
    }

    if let Some(phantom) = cp.expect_phantom_gap {
        check(
            s.app.has_phantom_gap() == phantom,
            format!(
                "[{}] expected has_phantom_gap={}",
                cp.checkpoint_id, phantom
            ),
        )?;
    }

    if let Some(dirty) = cp.expect_doc_dirty {
        check(
            s.app.doc_dirty() == dirty,
            format!("[{}] expected doc_dirty={}", cp.checkpoint_id, dirty),
        )?;
    }

    if let Some(focus) = cp.expect_draft_focus_mode {
        check(
            s.app.config().draft_focus_mode == focus,
            format!("[{}] expected draft_focus_mode={}", cp.checkpoint_id, focus),
        )?;
    }

    if let Some(fam) = &cp.expect_font_family {
        let expected = parse_font_family(fam)?;
        check(
            s.app.config().font_family == expected,
            format!(
                "[{}] expected font_family {:?}, got {:?}",
                cp.checkpoint_id,
                expected,
                s.app.config().font_family
            ),
        )?;
    }

    if let Some(weight) = cp.expect_font_weight {
        check(
            s.app.config().font_weight == weight,
            format!(
                "[{}] expected font_weight {}, got {}",
                cp.checkpoint_id,
                weight,
                s.app.config().font_weight
            ),
        )?;
    }

    if let Some(b) = cp.expect_brightness {
        check(
            s.hw.state.brightness == b && s.app.config().brightness == Some(b),
            format!(
                "[{}] expected brightness {} (hw={}, cfg={:?})",
                cp.checkpoint_id,
                b,
                s.hw.state.brightness,
                s.app.config().brightness
            ),
        )?;
    }

    if let Some(w) = cp.expect_warmth {
        check(
            s.hw.state.warmth == w && s.app.config().warmth == Some(w),
            format!(
                "[{}] expected warmth {} (hw={}, cfg={:?})",
                cp.checkpoint_id,
                w,
                s.hw.state.warmth,
                s.app.config().warmth
            ),
        )?;
    }

    if let Some(min_drafts) = cp.expect_draft_count_min {
        check(
            s.app.drafts().summaries().len() >= min_drafts,
            format!(
                "[{}] expected >= {} drafts, got {}",
                cp.checkpoint_id,
                min_drafts,
                s.app.drafts().summaries().len()
            ),
        )?;
    }

    if let Some(armed) = cp.expect_exit_confirm_armed {
        check(
            s.app.exit_confirm_armed() == armed,
            format!(
                "[{}] expected exit_confirm_armed={}",
                cp.checkpoint_id, armed
            ),
        )?;
    }

    if let Some(req) = cp.expect_exit_requested {
        check(
            s.app.exit_requested() == req,
            format!("[{}] expected exit_requested={}", cp.checkpoint_id, req),
        )?;
    }

    if let Some(reason) = &cp.expect_exit_reason {
        let expected = parse_exit_reason(reason)?;
        check(
            s.app.exit_reason() == Some(expected),
            format!(
                "[{}] expected exit_reason {:?}, got {:?}",
                cp.checkpoint_id,
                expected,
                s.app.exit_reason()
            ),
        )?;
    }

    if let Some(confirmed) = cp.expect_pairing_confirmed {
        let actual = s
            .app
            .bt()
            .active_pairing_prompt()
            .is_some_and(|p| p.confirmed_by_user);
        check(
            actual == confirmed,
            format!(
                "[{}] expected pairing confirmed_by_user={}, got {}",
                cp.checkpoint_id, confirmed, actual
            ),
        )?;
    }

    if let Some(count) = cp.expect_draw_count {
        check(
            calls.len() == count,
            format!(
                "[{}] expected {} draw calls, got {:?}",
                cp.checkpoint_id, count, calls
            ),
        )?;
    }

    if let Some(min_count) = cp.expect_draw_count_min {
        check(
            calls.len() >= min_count,
            format!(
                "[{}] expected >= {} draw calls, got {:?}",
                cp.checkpoint_id, min_count, calls
            ),
        )?;
    }

    if let Some(wf) = &cp.expect_waveform {
        let expected = parse_waveform(wf)?;
        check(
            !calls.is_empty() && calls.iter().all(|c| c.waveform == expected),
            format!(
                "[{}] expected all draw calls with waveform {:?}, got {:?}",
                cp.checkpoint_id, expected, calls
            ),
        )?;
    }

    if let Some(flashing) = cp.expect_flashing {
        check(
            !calls.is_empty() && calls.iter().all(|c| c.is_flashing == flashing),
            format!(
                "[{}] expected all draw calls with is_flashing={}, got {:?}",
                cp.checkpoint_id, flashing, calls
            ),
        )?;
    }

    if cp.expect_native_full_rect == Some(true) {
        check(
            !calls.is_empty()
                && calls
                    .iter()
                    .all(|c| usize::from(c.w) == NATIVE_W && usize::from(c.h) == NATIVE_H),
            format!(
                "[{}] expected native full-rect draw call ({}x{}), got {:?}",
                cp.checkpoint_id, NATIVE_W, NATIVE_H, calls
            ),
        )?;
    }

    if let Some(min_wait) = cp.expect_wait_calls_min {
        check(
            s.display.wait_calls() >= min_wait,
            format!(
                "[{}] expected wait_calls >= {}, got {}",
                cp.checkpoint_id,
                min_wait,
                s.display.wait_calls()
            ),
        )?;
    }

    verify_overlay_and_diff_semantics(s, cp)?;

    if cp.requires_real_assets_for_ink && assets.is_real() {
        check(
            s.display.panel_pixels().iter().any(|&p| p < 0xFF),
            format!(
                "[{}] real assets mode must render non-white ink",
                cp.checkpoint_id
            ),
        )?;
    }

    Ok(())
}

fn verify_overlay_and_diff_semantics(
    s: &SimSession,
    cp: &CheckpointManifestEntry,
) -> Result<(), String> {
    if let Some(label) = &cp.expect_editor_overlay {
        check(
            editor_overlay_matches(s.app.editor_overlay(), label)?,
            format!(
                "[{}] expected editor_overlay={label:?}, got {:?}",
                cp.checkpoint_id,
                s.app.editor_overlay()
            ),
        )?;
    }

    if let Some(target) = &cp.expect_ime_target {
        let expected = parse_ime_target(target)?;
        check(
            s.app.ime_target() == expected,
            format!(
                "[{}] expected ime_target {:?}, got {:?}",
                cp.checkpoint_id,
                expected,
                s.app.ime_target()
            ),
        )?;
    }

    if let Some(expected_base) = &cp.expect_furigana_base {
        check(
            matches!(
                s.app.editor_overlay(),
                Some(EditorOverlay::FuriganaEdit(f)) if f.base_text == *expected_base
            ),
            format!(
                "[{}] expected FuriganaEdit base_text {:?}, got {:?}",
                cp.checkpoint_id,
                expected_base,
                s.app.editor_overlay()
            ),
        )?;
    }

    if cp.expect_furigana_card_above_candidate_bar == Some(true) {
        let card = s
            .app
            .last_furigana_layout()
            .ok_or_else(|| format!("[{}] furigana overlay layout missing", cp.checkpoint_id))?
            .card;
        let bar = s
            .app
            .last_candidate_bar()
            .ok_or_else(|| format!("[{}] candidate bar layout missing", cp.checkpoint_id))?;
        check(
            !bar.slots.is_empty(),
            format!("[{}] candidate bar has zero slots", cp.checkpoint_id),
        )?;
        check(
            card.bottom < bar.slots[0].rect.top,
            format!(
                "[{}] furigana card bottom {} overlaps candidate bar top {}",
                cp.checkpoint_id, card.bottom, bar.slots[0].rect.top
            ),
        )?;
        if let Some(note_rect) = bar.note_rect {
            check(
                card.bottom < note_rect.top,
                format!(
                    "[{}] furigana card bottom {} overlaps candidate note top {}",
                    cp.checkpoint_id, card.bottom, note_rect.top
                ),
            )?;
        }
    }

    if let Some(expected_word) = &cp.expect_lexicon_word {
        check(
            matches!(
                s.app.editor_overlay(),
                Some(EditorOverlay::Lexicon(l)) if l.query_word == *expected_word
            ),
            format!(
                "[{}] expected Lexicon query_word {:?}, got {:?}",
                cp.checkpoint_id,
                expected_word,
                s.app.editor_overlay()
            ),
        )?;
    }

    if let Some(expected_ro) = cp.expect_lexicon_read_only {
        check(
            matches!(
                s.app.editor_overlay(),
                Some(EditorOverlay::Lexicon(l)) if l.read_only == expected_ro
            ),
            format!(
                "[{}] expected Lexicon read_only={}, got {:?}",
                cp.checkpoint_id,
                expected_ro,
                s.app.editor_overlay()
            ),
        )?;
    }

    if let Some(min_defs) = cp.expect_lexicon_definitions_min {
        let actual = match s.app.editor_overlay() {
            Some(EditorOverlay::Lexicon(l)) => l.definitions.len(),
            other => {
                return Err(format!(
                    "[{}] expected Lexicon overlay for definitions check, got {:?}",
                    cp.checkpoint_id, other
                ))
            }
        };
        check(
            actual >= min_defs,
            format!(
                "[{}] expected >= {} lexicon definitions, got {}",
                cp.checkpoint_id, min_defs, actual
            ),
        )?;
    }

    if let Some(min_cands) = cp.expect_lexicon_candidates_min {
        let actual = match s.app.editor_overlay() {
            Some(EditorOverlay::Lexicon(l)) => l.candidates.len(),
            other => {
                return Err(format!(
                    "[{}] expected Lexicon overlay for candidates check, got {:?}",
                    cp.checkpoint_id, other
                ))
            }
        };
        check(
            actual >= min_cands,
            format!(
                "[{}] expected >= {} lexicon candidates, got {}",
                cp.checkpoint_id, min_cands, actual
            ),
        )?;
    }

    if let Some(expected) = cp.expect_split_diff_active {
        check(
            s.app.is_split_diff_active() == expected,
            format!(
                "[{}] expected is_split_diff_active={}, got {}",
                cp.checkpoint_id,
                expected,
                s.app.is_split_diff_active()
            ),
        )?;
    }

    if let Some(expected) = cp.expect_active_doc_read_only {
        check(
            s.app.active_document().is_read_only() == expected,
            format!(
                "[{}] expected active_document.is_read_only={}, got {}",
                cp.checkpoint_id,
                expected,
                s.app.active_document().is_read_only()
            ),
        )?;
    }

    Ok(())
}
