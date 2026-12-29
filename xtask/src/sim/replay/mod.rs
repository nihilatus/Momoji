mod assert_state;
mod checkpoints;
mod parse;

use assert_state::{run_assert_state, AssertStateContext};
use checkpoints::verify_checkpoint_semantics;
use parse::{build_menu_action, parse_key_code, parse_lifecycle, parse_pairing_kind};

use crate::sim::harness::{ScenarioResult, SimAssets, SimRenderOptions, SimSession};
use momoji::app::RefreshMode;
use momoji::bluetooth::PairingUiAction;
use momoji::hardware::HardwareBackend;
use momoji::kernel::{
    BtDeviceRow, BtStatusKind, HardwareKeyStroke, KeyCode, PairingPrompt, PairingSummaryKind,
    SysfsKeyboardNode,
};
use momoji::ui::{
    compute_pairing_dialog_layout, compute_recovery_dialog_layout, menu_trigger_rect,
};
use momoji_test_support::replay::{
    load_checkpoint_manifest, load_replay_steps, CheckpointManifestEntry, ReplayOp,
};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(super) fn check(cond: bool, msg: impl Into<String>) -> Result<(), String> {
    if cond {
        Ok(())
    } else {
        Err(msg.into())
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
                    st.status = BtStatusKind::Custom(status_text.clone());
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
                        let st = s.app.ime().render_state();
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
                        let st = s.app.ime().render_state();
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
                    s.app
                        .bt()
                        .pairing_sink()
                        .set_responder(Arc::new(move |act| {
                            actions_cb.lock().unwrap().push(act);
                        }));
                    pairing_actions = Some(actions);
                }
                ReplayOp::ShowPairingPrompt { fixture, kind } => {
                    let sink = s.app.bt().pairing_sink();
                    let prompt_id = sink.next_prompt_id();
                    let fx = momoji_test_support::pairing_prompt(fixture);
                    sink.show(PairingPrompt {
                        id: prompt_id,
                        kind: parse_pairing_kind(kind)?,
                        device_mac: fx.device_mac,
                        device_name: fx.device_name,
                        code: fx.code,
                        entered: fx.entered,
                        summary: PairingSummaryKind::Custom(fx.summary),
                        confirmed_by_user: false,
                    });
                    last_prompt_id = Some(prompt_id);
                }
                ReplayOp::TapPairingConfirm => {
                    let (lw, lh) = s.logical_size();
                    let active = s
                        .app
                        .bt()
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
                            |app| app.bt().latest().devices.len() == *expected_len,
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
                    let ctx = AssertStateContext {
                        snapshots: &snapshots,
                        last_key_refresh,
                        last_tapped_candidate: last_tapped_candidate.as_deref(),
                        pairing_actions: pairing_actions.as_ref(),
                        last_prompt_id,
                    };
                    run_assert_state(&s, check_name, expected_str.as_deref(), &ctx)?;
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
