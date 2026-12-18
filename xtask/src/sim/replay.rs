use crate::sim::harness::{
    RecordedDrawCall, ScenarioResult, SimAssets, SimRenderOptions, SimSession, NATIVE_H, NATIVE_W,
};
use momoji::app::{ExitReason, RefreshMode};
use momoji::bluetooth::{BtDeviceRow, PairingPrompt, PairingPromptKind, PairingUiAction};
use momoji::config::{ScreenOrientation, WriterFontFamily};
use momoji::display::Waveform;
use momoji::hardware::HardwareBackend;
use momoji::ime::{
    HardwareKeyStroke, ImePhase, KeyCode, PhysicalKeyboardLayout, SpaceWidthMode,
    VerticalImeArrowMode, WritingDirection,
};
use momoji::input::{KeyboardLifecycle, SysfsKeyboardNode};
use momoji::ui::{
    compute_pairing_dialog_layout, compute_recovery_dialog_layout, menu_trigger_rect, MenuTab,
    MenuTouchAction,
};
use momoji_test_support::replay::{
    load_checkpoint_manifest, load_replay_steps, CheckpointManifestEntry, ReplayOp,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn check(cond: bool, msg: impl Into<String>) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(msg.into())
    }
}

fn parse_key_code(name: &str) -> Result<KeyCode, String> {
    match name {
        "Enter" => Ok(KeyCode::Enter),
        "Space" => Ok(KeyCode::Space),
        "Backspace" => Ok(KeyCode::Backspace),
        "Up" => Ok(KeyCode::Up),
        "Down" => Ok(KeyCode::Down),
        "Left" => Ok(KeyCode::Left),
        "Right" => Ok(KeyCode::Right),
        "Escape" => Ok(KeyCode::Escape),
        "LeftBracket" => Ok(KeyCode::LeftBracket),
        "RightBracket" => Ok(KeyCode::RightBracket),
        "Z" => Ok(KeyCode::Z),
        "Y" => Ok(KeyCode::Y),
        "W" => Ok(KeyCode::W),
        "S" => Ok(KeyCode::S),
        "L" => Ok(KeyCode::L),
        "D" => Ok(KeyCode::D),
        "O" => Ok(KeyCode::O),
        "G" => Ok(KeyCode::G),
        "E" => Ok(KeyCode::E),
        "B" => Ok(KeyCode::B),
        "PageUp" => Ok(KeyCode::PageUp),
        "PageDown" => Ok(KeyCode::PageDown),
        other => Err(format!("unsupported replay KeyCode: {other:?}")),
    }
}

fn parse_menu_tab(name: &str) -> Result<MenuTab, String> {
    match name {
        "Basic" => Ok(MenuTab::Basic),
        "Text" => Ok(MenuTab::Text),
        "Input" => Ok(MenuTab::Input),
        "Draft" => Ok(MenuTab::Draft),
        "Bluetooth" => Ok(MenuTab::Bluetooth),
        other => Err(format!("unknown MenuTab: {other:?}")),
    }
}

fn parse_keyboard_layout(name: &str) -> Result<PhysicalKeyboardLayout, String> {
    match name {
        "Us" => Ok(PhysicalKeyboardLayout::Us),
        "Jis" => Ok(PhysicalKeyboardLayout::Jis),
        other => Err(format!("unknown PhysicalKeyboardLayout: {other:?}")),
    }
}

fn parse_font_family(name: &str) -> Result<WriterFontFamily, String> {
    match name {
        "Mincho" => Ok(WriterFontFamily::Mincho),
        "Gothic" => Ok(WriterFontFamily::Gothic),
        "Kyokasho" => Ok(WriterFontFamily::Kyokasho),
        other => Err(format!("unknown WriterFontFamily: {other:?}")),
    }
}

fn parse_space_width_mode(name: &str) -> Result<SpaceWidthMode, String> {
    match name {
        "GenkoFullWidth" => Ok(SpaceWidthMode::GenkoFullWidth),
        "MarkdownHalfWidth" => Ok(SpaceWidthMode::MarkdownHalfWidth),
        other => Err(format!("unknown SpaceWidthMode: {other:?}")),
    }
}

fn parse_vertical_arrow_mode(name: &str) -> Result<VerticalImeArrowMode, String> {
    match name {
        "StandardIme" => Ok(VerticalImeArrowMode::StandardIme),
        "VisualDirection" => Ok(VerticalImeArrowMode::VisualDirection),
        other => Err(format!("unknown VerticalImeArrowMode: {other:?}")),
    }
}

fn parse_orientation(name: &str) -> Result<ScreenOrientation, String> {
    match name {
        "Portrait0" => Ok(ScreenOrientation::Portrait0),
        "Landscape90" => Ok(ScreenOrientation::Landscape90),
        "Portrait180" => Ok(ScreenOrientation::Portrait180),
        "Landscape270" => Ok(ScreenOrientation::Landscape270),
        other => Err(format!("unknown ScreenOrientation: {other:?}")),
    }
}

fn parse_direction(name: &str) -> Result<WritingDirection, String> {
    match name {
        "VerticalRl" => Ok(WritingDirection::VerticalRl),
        "Horizontal" => Ok(WritingDirection::Horizontal),
        other => Err(format!("unknown WritingDirection: {other:?}")),
    }
}

fn parse_ime_phase(name: &str) -> Result<ImePhase, String> {
    match name {
        "Idle" => Ok(ImePhase::Idle),
        "PreEdit" => Ok(ImePhase::PreEdit),
        "InlineConvert" => Ok(ImePhase::InlineConvert),
        "CandidateBar" => Ok(ImePhase::CandidateBar),
        other => Err(format!("unknown ImePhase: {other:?}")),
    }
}

fn parse_waveform(name: &str) -> Result<Waveform, String> {
    match name {
        "Gc16" => Ok(Waveform::Gc16),
        "Du" => Ok(Waveform::Du),
        "A2" => Ok(Waveform::A2),
        "Auto" => Ok(Waveform::Auto),
        other => Err(format!("unknown Waveform: {other:?}")),
    }
}

fn parse_exit_reason(name: &str) -> Result<ExitReason, String> {
    match name {
        "ReturnToKobo" => Ok(ExitReason::ReturnToKobo),
        "LowBattery" => Ok(ExitReason::LowBattery),
        other => Err(format!("unknown ExitReason: {other:?}")),
    }
}

fn parse_lifecycle(name: &str) -> Result<KeyboardLifecycle, String> {
    match name {
        "ReaderAttached" => Ok(KeyboardLifecycle::ReaderAttached),
        "InputObserved" => Ok(KeyboardLifecycle::InputObserved),
        "Disconnected" => Ok(KeyboardLifecycle::Disconnected),
        other => Err(format!("unknown KeyboardLifecycle: {other:?}")),
    }
}

fn parse_pairing_kind(name: &str) -> Result<PairingPromptKind, String> {
    match name {
        "ConfirmPasskey" => Ok(PairingPromptKind::ConfirmPasskey),
        "EnterOnKeyboard" => Ok(PairingPromptKind::EnterOnKeyboard),
        "Authorizing" => Ok(PairingPromptKind::Authorizing),
        other => Err(format!("unknown PairingPromptKind: {other:?}")),
    }
}

fn build_menu_action(
    action: &str,
    arg_str: Option<&str>,
    arg_int: Option<i64>,
    arg_bool: Option<bool>,
) -> Result<MenuTouchAction, String> {
    match action {
        "SelectTab" => {
            let tab = arg_str.ok_or("SelectTab requires arg_str")?;
            Ok(MenuTouchAction::SelectTab(parse_menu_tab(tab)?))
        }
        "SetKeyboardLayout" => {
            let layout = arg_str.ok_or("SetKeyboardLayout requires arg_str")?;
            Ok(MenuTouchAction::SetKeyboardLayout(parse_keyboard_layout(
                layout,
            )?))
        }
        "CloseMenu" => Ok(MenuTouchAction::CloseMenu),
        "SetJapaneseMode" => {
            let enabled = arg_bool.ok_or("SetJapaneseMode requires arg_bool")?;
            Ok(MenuTouchAction::SetJapaneseMode(enabled))
        }
        "SetFontFamily" => {
            let fam = arg_str.ok_or("SetFontFamily requires arg_str")?;
            Ok(MenuTouchAction::SetFontFamily(parse_font_family(fam)?))
        }
        "SetFontWeight" => {
            let w = arg_int.ok_or("SetFontWeight requires arg_int")?;
            let w_i8 = i8::try_from(w).map_err(|_| format!("invalid font weight: {w}"))?;
            Ok(MenuTouchAction::SetFontWeight(w_i8))
        }
        "SetBrightness" => {
            let b = arg_int.ok_or("SetBrightness requires arg_int")?;
            let b_u8 = u8::try_from(b).map_err(|_| format!("invalid brightness: {b}"))?;
            Ok(MenuTouchAction::SetBrightness(b_u8))
        }
        "SetWarmth" => {
            let w = arg_int.ok_or("SetWarmth requires arg_int")?;
            let w_u8 = u8::try_from(w).map_err(|_| format!("invalid warmth: {w}"))?;
            Ok(MenuTouchAction::SetWarmth(w_u8))
        }
        "SetSpaceWidthMode" => {
            let m = arg_str.ok_or("SetSpaceWidthMode requires arg_str")?;
            Ok(MenuTouchAction::SetSpaceWidthMode(parse_space_width_mode(
                m,
            )?))
        }
        "SetVerticalArrowMode" => {
            let m = arg_str.ok_or("SetVerticalArrowMode requires arg_str")?;
            Ok(MenuTouchAction::SetVerticalArrowMode(
                parse_vertical_arrow_mode(m)?,
            ))
        }
        "ToggleOpenDraftInSecondary" => Ok(MenuTouchAction::ToggleOpenDraftInSecondary),
        "OpenDraftInSecondary" => {
            let id = arg_str.ok_or("OpenDraftInSecondary requires arg_str")?;
            Ok(MenuTouchAction::OpenDraftInSecondary(id.to_string()))
        }
        "ArmExitConfirm" => Ok(MenuTouchAction::ArmExitConfirm),
        "ConfirmExit" => Ok(MenuTouchAction::ConfirmExit),
        other => Err(format!("unknown MenuTouchAction: {other:?}")),
    }
}

fn slug_from_checkpoint_id<'a>(scenario_id: &str, checkpoint_id: &'a str) -> &'a str {
    if let Some((prefix, _)) = scenario_id.split_once('_') {
        if let Some(rest) = checkpoint_id.strip_prefix(prefix) {
            if let Some(slug) = rest.strip_prefix('_') {
                return slug;
            }
        }
    }
    checkpoint_id
}

fn verify_checkpoint_semantics(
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

    let ime_st = s.app.ime.render_state();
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
            s.app.drafts.summaries().len() >= min_drafts,
            format!(
                "[{}] expected >= {} drafts, got {}",
                cp.checkpoint_id,
                min_drafts,
                s.app.drafts.summaries().len()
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
            .bt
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

pub fn run_replay_scenario(
    scenario_id: &'static str,
    description: &'static str,
    replay_rel_path: &str,
    assets: &SimAssets,
    out_dir: Option<&Path>,
    options: SimRenderOptions,
) -> ScenarioResult {
    let steps = load_replay_steps(replay_rel_path);
    let manifest = load_checkpoint_manifest("checkpoints.jsonl");
    let expected_checkpoints: Vec<CheckpointManifestEntry> = manifest
        .into_iter()
        .filter(|cp| cp.scenario == scenario_id)
        .collect();
    let mut checkpoint_by_id: HashMap<String, CheckpointManifestEntry> = expected_checkpoints
        .iter()
        .cloned()
        .map(|cp| (cp.checkpoint_id.clone(), cp))
        .collect();

    let mut seed_count = 0usize;
    while matches!(
        steps.get(seed_count).map(|s| &s.op),
        Some(ReplayOp::SeedFile { .. })
    ) {
        seed_count += 1;
    }

    let mut s = SimSession::new_with_seed(scenario_id, assets, out_dir, options, |sandbox| {
        for step in &steps[..seed_count] {
            if let ReplayOp::SeedFile { rel_path, content } = &step.op {
                let dst = sandbox.join(rel_path);
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent).expect("create seed parent dir");
                }
                fs::write(&dst, content).expect("write seed file");
            }
        }
    });

    let body_result: Result<(), String> = (|| {
        let mut snapshots: HashMap<String, String> = HashMap::new();
        let mut last_key_refresh = RefreshMode::None;
        let mut last_tapped_candidate: Option<String> = None;
        let mut pairing_actions: Option<Arc<Mutex<Vec<PairingUiAction>>>> = None;
        let mut last_prompt_id: Option<u64> = None;
        let mut observed_checkpoint_ids: Vec<String> = Vec::new();

        for step in &steps[seed_count..] {
            match &step.op {
                ReplayOp::SeedFile { .. } => {
                    return Err(format!(
                        "seq {}: seed_file must appear before runtime operations",
                        step.seq
                    ));
                }
                ReplayOp::BtMockInit {
                    powered,
                    status_text,
                    devices,
                    uhid_nodes,
                } => {
                    let mut st = s.bt_state.lock().unwrap();
                    st.powered = *powered;
                    st.status_text = status_text.clone();
                    st.devices = devices
                        .iter()
                        .map(|d| BtDeviceRow {
                            mac: d.mac.clone(),
                            name: d.name.clone(),
                            paired: d.paired,
                            connected: d.connected,
                            is_hid_candidate: d.is_hid_candidate,
                            is_keyboard_hint: d.is_keyboard_hint,
                        })
                        .collect();
                    st.uhid_nodes = uhid_nodes
                        .iter()
                        .map(|n| SysfsKeyboardNode {
                            name: n.name.clone(),
                            uniq: n.uniq.clone(),
                            phys: n.phys.clone(),
                            sysfs_path: PathBuf::from(&n.sysfs_path),
                        })
                        .collect();
                }
                ReplayOp::KeyboardLifecycle {
                    active_name,
                    lifecycle,
                } => {
                    let lc = parse_lifecycle(lifecycle)?;
                    s.app
                        .handle_keyboard_lifecycle_changed(active_name.clone(), lc);
                }
                ReplayOp::RenderInitial => {
                    s.render_initial();
                }
                ReplayOp::TypeAscii { text } => {
                    s.type_ascii(text)?;
                }
                ReplayOp::PressKey {
                    key,
                    shift,
                    ctrl,
                    alt,
                } => {
                    let kc = parse_key_code(key)?;
                    last_key_refresh =
                        s.press(HardwareKeyStroke::with_mods(kc, *shift, *ctrl, *alt));
                }
                ReplayOp::CycleCandidateUntil { surface, max_steps } => {
                    let cap = (*max_steps).min(32);
                    let mut matched = false;
                    for _ in 0..cap {
                        let st = s.app.ime.render_state();
                        if st
                            .active_candidates
                            .get(st.selected_candidate_index)
                            .is_some_and(|c| c.surface == *surface)
                        {
                            matched = true;
                            break;
                        }
                        s.press_key(KeyCode::Space);
                    }
                    if !matched {
                        let st = s.app.ime.render_state();
                        let candidates: Vec<&str> = st
                            .active_candidates
                            .iter()
                            .map(|c| c.surface.as_str())
                            .collect();
                        return Err(format!(
                            "seq {}: cycle_candidate_until exceeded max_steps ({}) waiting for {:?}; current candidates: {:?}",
                            step.seq, cap, surface, candidates
                        ));
                    }
                }
                ReplayOp::AdvanceTime { ms } => {
                    s.advance_time_and_tick(Duration::from_millis(*ms));
                }
                ReplayOp::TickAndRender => {
                    s.tick_and_render();
                }
                ReplayOp::DrainDrawCalls => {
                    let _ = s.display.take_calls();
                }
                ReplayOp::TapMenuTrigger => {
                    let (lw, lh) = s.logical_size();
                    s.tap_rect_center(menu_trigger_rect(lw, lh));
                }
                ReplayOp::TapMenuAction {
                    action,
                    arg_str,
                    arg_int,
                    arg_bool,
                } => {
                    let parsed =
                        build_menu_action(action, arg_str.as_deref(), *arg_int, *arg_bool)?;
                    s.tap_menu_exact(parsed)?;
                }
                ReplayOp::TapCandidateSlot { index } => {
                    let bar = s
                        .app
                        .last_candidate_bar()
                        .cloned()
                        .ok_or("candidate bar layout missing on tap_candidate_slot")?;
                    let slot =
                        bar.slots.get(*index).cloned().ok_or_else(|| {
                            format!("candidate slot index {} out of bounds", index)
                        })?;
                    last_tapped_candidate = Some(slot.surface.clone());
                    s.tap_rect_center(slot.rect);
                }
                ReplayOp::TapRecoveryAccept => {
                    let (lw, lh) = s.logical_size();
                    let rec_layout = compute_recovery_dialog_layout(lw, lh);
                    s.tap_rect_center(rec_layout.accept_btn);
                }
                ReplayOp::InitPairingRecorder => {
                    let actions: Arc<Mutex<Vec<PairingUiAction>>> =
                        Arc::new(Mutex::new(Vec::new()));
                    let actions_cb = Arc::clone(&actions);
                    s.app.bt.pairing_sink().set_responder(Arc::new(move |act| {
                        actions_cb.lock().unwrap().push(act);
                    }));
                    pairing_actions = Some(actions);
                }
                ReplayOp::ShowPairingPrompt { fixture, kind } => {
                    let sink = s.app.bt.pairing_sink();
                    let prompt_id = sink.next_prompt_id();
                    let fx = momoji_test_support::pairing_prompt(fixture);
                    sink.show(PairingPrompt {
                        id: prompt_id,
                        kind: parse_pairing_kind(kind)?,
                        device_mac: fx.device_mac,
                        device_name: fx.device_name,
                        code: fx.code,
                        entered: fx.entered,
                        summary: fx.summary,
                        confirmed_by_user: false,
                    });
                    last_prompt_id = Some(prompt_id);
                }
                ReplayOp::TapPairingConfirm => {
                    let (lw, lh) = s.logical_size();
                    let active = s
                        .app
                        .bt
                        .active_pairing_prompt()
                        .cloned()
                        .ok_or("active pairing prompt missing")?;
                    let pair_layout = compute_pairing_dialog_layout(lw, lh, &active);
                    let confirm_btn = pair_layout
                        .confirm_btn
                        .ok_or("confirm_btn missing on active pairing prompt")?;
                    s.tap_rect_center(confirm_btn);
                }
                ReplayOp::SetHwCharging { is_charging } => {
                    s.hw.state.is_charging = *is_charging;
                    s.app
                        .set_device_state(HardwareBackend::read_state(&mut s.hw));
                }
                ReplayOp::DrainBtUntilDevices {
                    expected_len,
                    timeout_ms,
                } => {
                    check(
                        s.drain_bt_until(
                            |app| app.bt.latest().devices.len() == *expected_len,
                            Duration::from_millis(*timeout_ms),
                        ),
                        format!("timed out waiting for {} mock BT devices", expected_len),
                    )?;
                }
                ReplayOp::RenderSleep => {
                    s.render_sleep_to_display()?;
                }
                ReplayOp::RenderStatus { message } => {
                    s.render_status_to_display(message)?;
                }
                ReplayOp::SnapshotText { name } => {
                    snapshots.insert(name.clone(), s.app.doc_buffer().text().to_string());
                }
                ReplayOp::AssertState {
                    check: check_name,
                    expected_str,
                } => {
                    run_assert_state(
                        &s,
                        check_name,
                        expected_str.as_deref(),
                        &snapshots,
                        last_key_refresh,
                        last_tapped_candidate.as_deref(),
                        pairing_actions.as_ref(),
                        last_prompt_id,
                    )?;
                }
                ReplayOp::Checkpoint { id, title, note } => {
                    let slug = slug_from_checkpoint_id(scenario_id, id);
                    let calls = s.capture(slug, title, note)?;
                    let cp = checkpoint_by_id.remove(id).ok_or_else(|| {
                        format!(
                            "checkpoint {:?} missing or duplicated in checkpoints.jsonl for scenario {}",
                            id, scenario_id
                        )
                    })?;
                    let frame_idx = observed_checkpoint_ids.len() + 1;
                    check(
                        cp.frame_index == frame_idx,
                        format!(
                            "checkpoint {:?} expected frame_index {}, observed {}",
                            id, cp.frame_index, frame_idx
                        ),
                    )?;
                    verify_checkpoint_semantics(&s, assets, &calls, &cp)?;
                    if let Some(golden) = s.golden_context() {
                        let key = format!("{}/{:02}_{}", scenario_id, frame_idx, slug);
                        let actual = s.panel_fingerprint();
                        if golden.update {
                            golden.record(&key, actual);
                        } else {
                            golden.compare(&key, &actual)?;
                        }
                    }
                    observed_checkpoint_ids.push(id.clone());
                }
            }
        }

        check(
            checkpoint_by_id.is_empty(),
            format!(
                "scenario {} did not reach all manifest checkpoints; missing: {:?}",
                scenario_id,
                checkpoint_by_id.keys().collect::<Vec<_>>()
            ),
        )?;

        Ok(())
    })();

    ScenarioResult {
        id: scenario_id.to_string(),
        description,
        frames: std::mem::take(&mut s.frames),
        error: body_result.err(),
    }
}

#[allow(clippy::too_many_arguments)] // assertion helper takes the session plus expected-state fields
fn run_assert_state(
    s: &SimSession,
    check_name: &str,
    expected_str: Option<&str>,
    snapshots: &HashMap<String, String>,
    last_key_refresh: RefreshMode,
    last_tapped_candidate: Option<&str>,
    pairing_actions: Option<&Arc<Mutex<Vec<PairingUiAction>>>>,
    last_prompt_id: Option<u64>,
) -> Result<(), String> {
    match check_name {
        "text_ne_snapshot" => {
            let key = expected_str.ok_or("text_ne_snapshot requires expected_str")?;
            let snap = snapshots
                .get(key)
                .ok_or_else(|| format!("unknown snapshot {key:?}"))?;
            check(
                s.app.doc_buffer().text() != *snap,
                format!("expected doc text to differ from snapshot {key:?}"),
            )
        }
        "text_eq_snapshot" => {
            let key = expected_str.ok_or("text_eq_snapshot requires expected_str")?;
            let snap = snapshots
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
                s.app.ime.phase() == expected,
                format!(
                    "expected IME phase {:?}, got {:?}",
                    expected,
                    s.app.ime.phase()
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
            let surface = last_tapped_candidate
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
            let expected = match expected_str {
                Some("true") => true,
                Some("false") => false,
                other => return Err(format!("invalid learning_dirty expected_str: {other:?}")),
            };
            check(
                s.app.ime.kkc_engine.user_store.is_learning_dirty() == expected,
                format!("expected learning_dirty={}", expected),
            )
        }
        "learned_freq_contains_last_tapped_candidate" => {
            let surface = last_tapped_candidate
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
            let expected = match expected_str {
                Some("true") => true,
                Some("false") => false,
                other => return Err(format!("invalid japanese_mode expected_str: {other:?}")),
            };
            check(
                s.app.config().ime.japanese_mode == expected,
                format!("expected japanese_mode={}", expected),
            )
        }
        "draft_focus_mode" => {
            let expected = match expected_str {
                Some("true") => true,
                Some("false") => false,
                other => return Err(format!("invalid draft_focus_mode expected_str: {other:?}")),
            };
            check(
                s.app.config().draft_focus_mode == expected,
                format!("expected draft_focus_mode={}", expected),
            )
        }
        "last_key_refresh_none" => check(
            last_key_refresh == RefreshMode::None,
            format!("expected RefreshMode::None, got {:?}", last_key_refresh),
        ),
        "menu_open" => {
            let expected = match expected_str {
                Some("true") => true,
                Some("false") => false,
                other => return Err(format!("invalid menu_open expected_str: {other:?}")),
            };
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
            let expected = match expected_str {
                Some("true") => true,
                Some("false") => false,
                other => return Err(format!("invalid pending_recovery expected_str: {other:?}")),
            };
            check(
                s.app.has_pending_recovery() == expected,
                format!("expected has_pending_recovery={}", expected),
            )
        }
        "pairing_action_recorded" => {
            let expected_kind =
                expected_str.ok_or("pairing_action_recorded requires expected_str")?;
            let actions = pairing_actions
                .ok_or("pairing recorder not initialized")?
                .lock()
                .unwrap();
            let prompt_id = last_prompt_id.ok_or("no pairing prompt recorded")?;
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
            s.app.bt.active_pairing_prompt().is_none(),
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
        other => Err(format!("unknown assert_state check: {other:?}")),
    }
}
