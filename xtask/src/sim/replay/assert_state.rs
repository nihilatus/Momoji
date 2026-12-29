use super::check;
use super::checkpoints::editor_overlay_matches;
use super::parse::{parse_direction, parse_exit_reason, parse_ime_phase, parse_orientation};
use crate::sim::harness::SimSession;
use momoji::app::RefreshMode;
use momoji::bluetooth::PairingUiAction;
use momoji::kernel::{SpaceWidthMode, VerticalImeArrowMode};
use std::collections::HashMap;
use std::fs;
use std::sync::{Arc, Mutex};

pub(super) struct AssertStateContext<'a> {
    pub(super) snapshots: &'a HashMap<String, String>,
    pub(super) last_key_refresh: RefreshMode,
    pub(super) last_tapped_candidate: Option<&'a str>,
    pub(super) pairing_actions: Option<&'a Arc<Mutex<Vec<PairingUiAction>>>>,
    pub(super) last_prompt_id: Option<u64>,
}

fn parse_bool_arg(check_name: &str, expected_str: Option<&str>) -> Result<bool, String> {
    match expected_str {
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        other => Err(format!("invalid {check_name} expected_str: {other:?}")),
    }
}

pub(super) fn run_assert_state(
    s: &SimSession,
    check_name: &str,
    expected_str: Option<&str>,
    ctx: &AssertStateContext<'_>,
) -> Result<(), String> {
    match check_name {
        "text_ne_snapshot" => {
            let key = expected_str.ok_or("text_ne_snapshot requires expected_str")?;
            let snap = ctx
                .snapshots
                .get(key)
                .ok_or_else(|| format!("unknown snapshot {key:?}"))?;
            check(
                s.app.doc_buffer().text() != *snap,
                format!("expected doc text to differ from snapshot {key:?}"),
            )
        }
        "text_eq_snapshot" => {
            let key = expected_str.ok_or("text_eq_snapshot requires expected_str")?;
            let snap = ctx
                .snapshots
                .get(key)
                .ok_or_else(|| format!("unknown snapshot {key:?}"))?;
            check(
                s.app.doc_buffer().text() == *snap,
                format!("expected doc text to match snapshot {key:?}"),
            )
        }
        "doc_clean" => check(!s.app.doc_dirty(), "expected doc_dirty == false"),
        "saved_draft_matches_buffer" => {
            let saved_path = s
                .sandbox_dir()
                .join("drafts")
                .join(s.app.current_draft_id());
            let disk_text = fs::read_to_string(&saved_path).map_err(|e| {
                format!("failed reading saved draft {}: {}", saved_path.display(), e)
            })?;
            check(
                disk_text == s.app.doc_buffer().text(),
                "saved draft content on disk must match doc_buffer",
            )
        }
        "ime_phase" => {
            let expected = parse_ime_phase(expected_str.ok_or("ime_phase requires expected_str")?)?;
            check(
                s.app.ime().phase() == expected,
                format!(
                    "expected IME phase {:?}, got {:?}",
                    expected,
                    s.app.ime().phase()
                ),
            )
        }
        "text_contains" => {
            let needle = expected_str.ok_or("text_contains requires expected_str")?;
            check(
                s.app.doc_buffer().text().contains(needle),
                format!(
                    "doc_buffer {:?} missing {:?}",
                    s.app.doc_buffer().text(),
                    needle
                ),
            )
        }
        "text_ends_with" => {
            let suffix = expected_str.ok_or("text_ends_with requires expected_str")?;
            check(
                s.app.doc_buffer().text().ends_with(suffix),
                format!(
                    "doc_buffer {:?} expected to end with {:?}",
                    s.app.doc_buffer().text(),
                    suffix
                ),
            )
        }
        "text_contains_last_tapped_candidate" => {
            let surface = ctx
                .last_tapped_candidate
                .ok_or("no tapped candidate recorded for text_contains_last_tapped_candidate")?;
            check(
                s.app.doc_buffer().text().contains(surface),
                format!(
                    "doc_buffer {:?} missing tapped candidate {:?}",
                    s.app.doc_buffer().text(),
                    surface
                ),
            )
        }
        "learning_dirty" => {
            let expected = parse_bool_arg("learning_dirty", expected_str)?;
            check(
                s.app
                    .ime()
                    .learning_store()
                    .is_some_and(|store| store.is_learning_dirty())
                    == expected,
                format!("expected learning_dirty={}", expected),
            )
        }
        "learned_freq_contains_last_tapped_candidate" => {
            let surface = ctx
                .last_tapped_candidate
                .ok_or("no tapped candidate recorded for learned_freq check")?;
            let learned_path = s.sandbox_dir().join("dict/learned_freq.tsv");
            let learned_tsv = fs::read_to_string(&learned_path)
                .map_err(|e| format!("learned_freq.tsv not persisted: {}", e))?;
            check(
                learned_tsv.contains(surface),
                format!("learned_freq.tsv missing {:?}: {}", surface, learned_tsv),
            )
        }
        "direction" => {
            let expected = parse_direction(expected_str.ok_or("direction requires expected_str")?)?;
            check(
                s.app.config().direction == expected,
                format!(
                    "expected direction {:?}, got {:?}",
                    expected,
                    s.app.config().direction
                ),
            )
        }
        "orientation" => {
            let expected =
                parse_orientation(expected_str.ok_or("orientation requires expected_str")?)?;
            check(
                s.app.config().orientation == expected,
                format!(
                    "expected orientation {:?}, got {:?}",
                    expected,
                    s.app.config().orientation
                ),
            )
        }
        "japanese_mode" => {
            let expected = parse_bool_arg("japanese_mode", expected_str)?;
            check(
                s.app.config().ime.native_mode == expected,
                format!("expected japanese_mode={}", expected),
            )
        }
        "draft_focus_mode" => {
            let expected = parse_bool_arg("draft_focus_mode", expected_str)?;
            check(
                s.app.config().draft_focus_mode == expected,
                format!("expected draft_focus_mode={}", expected),
            )
        }
        "last_key_refresh_none" => check(
            ctx.last_key_refresh == RefreshMode::None,
            format!("expected RefreshMode::None, got {:?}", ctx.last_key_refresh),
        ),
        "menu_open" => {
            let expected = parse_bool_arg("menu_open", expected_str)?;
            check(
                s.app.menu_open() == expected,
                format!("expected menu_open={}", expected),
            )
        }
        "hw_frontlight" => {
            let raw = expected_str.ok_or("hw_frontlight requires expected_str")?;
            let (b_str, w_str) = raw
                .split_once(',')
                .ok_or_else(|| format!("invalid hw_frontlight spec: {raw:?}"))?;
            let b: u8 = b_str.parse().map_err(|e| format!("bad brightness: {e}"))?;
            let w: u8 = w_str.parse().map_err(|e| format!("bad warmth: {e}"))?;
            check(
                s.hw.state.brightness == b
                    && s.hw.state.warmth == w
                    && s.app.config().brightness == Some(b)
                    && s.app.config().warmth == Some(w),
                format!(
                    "frontlight mismatch: hw=({}, {}), cfg=({:?}, {:?})",
                    s.hw.state.brightness,
                    s.hw.state.warmth,
                    s.app.config().brightness,
                    s.app.config().warmth
                ),
            )
        }
        "ime_prefs_input_tab" => check(
            s.app.config().ime.space_width_mode == SpaceWidthMode::MarkdownHalfWidth
                && s.app.config().ime.vertical_arrow_mode == VerticalImeArrowMode::VisualDirection,
            "Input tab toggles must update ImePrefs",
        ),
        "pending_recovery" => {
            let expected = parse_bool_arg("pending_recovery", expected_str)?;
            check(
                s.app.has_pending_recovery() == expected,
                format!("expected has_pending_recovery={}", expected),
            )
        }
        "pairing_action_recorded" => {
            let expected_kind =
                expected_str.ok_or("pairing_action_recorded requires expected_str")?;
            let actions = ctx
                .pairing_actions
                .ok_or("pairing recorder not initialized")?
                .lock()
                .unwrap();
            let prompt_id = ctx.last_prompt_id.ok_or("no pairing prompt recorded")?;
            let needle = match expected_kind {
                "Rendered" => PairingUiAction::Rendered { prompt_id },
                "Confirm" => PairingUiAction::Confirm { prompt_id },
                "Cancel" => PairingUiAction::Cancel { prompt_id },
                other => return Err(format!("unknown PairingUiAction kind: {other:?}")),
            };
            check(
                actions.contains(&needle),
                format!("expected pairing action {:?} in {:?}", needle, *actions),
            )
        }
        "pairing_prompt_none" => check(
            s.app.bt().active_pairing_prompt().is_none(),
            "expected active_pairing_prompt().is_none()",
        ),
        "exit_requested" => {
            let reason = parse_exit_reason(
                expected_str.ok_or("exit_requested requires ExitReason expected_str")?,
            )?;
            check(
                s.app.exit_requested() && s.app.exit_reason() == Some(reason),
                format!(
                    "expected exit_requested=true and reason={:?}, got ({}, {:?})",
                    reason,
                    s.app.exit_requested(),
                    s.app.exit_reason()
                ),
            )
        }
        "editor_overlay" => {
            let label = expected_str.ok_or("editor_overlay requires expected_str")?;
            check(
                editor_overlay_matches(s.app.editor_overlay(), label)?,
                format!(
                    "expected editor_overlay={label:?}, got {:?}",
                    s.app.editor_overlay()
                ),
            )
        }
        "split_diff_active" => {
            let expected = parse_bool_arg("split_diff_active", expected_str)?;
            check(
                s.app.is_split_diff_active() == expected,
                format!(
                    "expected is_split_diff_active={}, got {}",
                    expected,
                    s.app.is_split_diff_active()
                ),
            )
        }
        "active_doc_read_only" => {
            let expected = parse_bool_arg("active_doc_read_only", expected_str)?;
            check(
                s.app.active_document().is_read_only() == expected,
                format!(
                    "expected active_document.is_read_only={}, got {}",
                    expected,
                    s.app.active_document().is_read_only()
                ),
            )
        }
        other => Err(format!("unknown assert_state check: {other:?}")),
    }
}
