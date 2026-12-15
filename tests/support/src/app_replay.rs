use crate::replay::{
    obj_get, obj_opt_bool, obj_opt_i64, obj_opt_str, obj_opt_str_list, obj_req_i64, obj_req_str,
    parse_json_object_line, BtMockDeviceSpec, BtMockUhidNodeSpec, JsonValue,
};
use crate::{replay_text, validate_relative_path};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppReplayStep {
    pub seq: u64,
    pub op: AppReplayOp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppReplayOp {
    NewSession {
        label: String,
        display_sentinel: Option<u8>,
        bt_last_mac: Option<String>,
        bt_last_name: Option<String>,
        last_draft_id: Option<String>,
        seed_files: Vec<(String, String)>,
        bt_devices: Vec<BtMockDeviceSpec>,
        uhid_nodes: Vec<BtMockUhidNodeSpec>,
    },
    SetBtMock {
        devices: Vec<BtMockDeviceSpec>,
        uhid_nodes: Vec<BtMockUhidNodeSpec>,
    },
    PushDisplayResults {
        results: Vec<String>,
    },
    TakeDisplayCalls {
        save_as: Option<String>,
    },
    FillDisplayPanel {
        value: u8,
    },
    SnapshotDisplayPanel {
        name: String,
    },
    InvalidateDisplayState,
    RenderAndFlush {
        mode: String,
    },
    TriggerTwoDisjointDirtyRegions,
    AdvanceTime {
        ms: u64,
    },
    TickTimers {
        expect_mode: Option<String>,
    },
    InitPairingRecorder,
    ShowPairingPrompt {
        fixture: String,
        kind: String,
    },
    HandleKey {
        key: String,
        shift: bool,
        ctrl: bool,
        alt: bool,
        expect_mode: Option<String>,
    },
    HandleTouchLogical {
        lx: i64,
        ly: i64,
        expect_mode: Option<String>,
    },
    ApplyMenuAction {
        action: String,
        arg_str: Option<String>,
        arg_int: Option<i64>,
        arg_bool: Option<bool>,
        expect_mode: Option<String>,
    },
    SetMenuState {
        menu_open: Option<bool>,
        active_tab: Option<String>,
    },
    KeyboardLifecycle {
        active_name: Option<String>,
        lifecycle: String,
        expect_mode: Option<String>,
    },
    WaitBtRefreshCalls {
        min_calls: usize,
        timeout_ms: u64,
    },
    SleepMs {
        ms: u64,
    },
    TickUntilBtMac {
        mac: String,
        timeout_ms: u64,
    },
    InsertText {
        text: String,
        mark_dirty: bool,
    },
    UndoDoc {
        mark_dirty: bool,
    },
    RecordLearning {
        yomi: String,
        surface: String,
    },
    FlushAndSave {
        show_notice: bool,
        expect_manuscript_saved: Option<bool>,
    },
    SaveDraftDirect {
        draft_id: String,
        content: String,
    },
    BlockPathWithDir {
        target: String,
    },
    AcceptRecovery {
        expect_ok: bool,
    },
    DeferRecovery,
    AssertApp {
        check: String,
        expected_str: Option<String>,
        expected_int: Option<i64>,
        expected_bool: Option<bool>,
        expected_list: Vec<String>,
    },
}

fn parse_seed_files(fields: &[(String, JsonValue)], ctx: &str) -> Vec<(String, String)> {
    let Some(val) = obj_get(fields, "seed_files") else {
        return Vec::new();
    };
    let arr = val
        .as_array()
        .unwrap_or_else(|| panic!("seed_files must be array in {ctx}"));
    arr.iter()
        .enumerate()
        .map(|(i, item)| {
            let obj = item
                .as_object()
                .unwrap_or_else(|| panic!("seed_files[{i}] must be object in {ctx}"));
            let sctx = format!("{ctx} seed_files[{i}]");
            let rel_path = obj_req_str(obj, "rel_path", &sctx);
            let _ = validate_relative_path(rel_path);
            let content = obj_req_str(obj, "content", &sctx).to_string();
            (rel_path.to_string(), content)
        })
        .collect()
}

fn parse_bt_devices(fields: &[(String, JsonValue)], ctx: &str) -> Vec<BtMockDeviceSpec> {
    let Some(val) = obj_get(fields, "bt_devices") else {
        return Vec::new();
    };
    let arr = val
        .as_array()
        .unwrap_or_else(|| panic!("bt_devices must be array in {ctx}"));
    arr.iter()
        .enumerate()
        .map(|(i, item)| {
            let obj = item
                .as_object()
                .unwrap_or_else(|| panic!("bt_devices[{i}] must be object in {ctx}"));
            let dctx = format!("{ctx} bt_devices[{i}]");
            BtMockDeviceSpec {
                mac: obj_req_str(obj, "mac", &dctx).to_string(),
                name: obj_req_str(obj, "name", &dctx).to_string(),
                paired: obj_opt_bool(obj, "paired", &dctx).unwrap_or(false),
                connected: obj_opt_bool(obj, "connected", &dctx).unwrap_or(false),
                is_hid_candidate: obj_opt_bool(obj, "is_hid_candidate", &dctx).unwrap_or(false),
                is_keyboard_hint: obj_opt_bool(obj, "is_keyboard_hint", &dctx).unwrap_or(false),
            }
        })
        .collect()
}

fn parse_uhid_nodes(fields: &[(String, JsonValue)], ctx: &str) -> Vec<BtMockUhidNodeSpec> {
    let Some(val) = obj_get(fields, "uhid_nodes") else {
        return Vec::new();
    };
    let arr = val
        .as_array()
        .unwrap_or_else(|| panic!("uhid_nodes must be array in {ctx}"));
    arr.iter()
        .enumerate()
        .map(|(i, item)| {
            let obj = item
                .as_object()
                .unwrap_or_else(|| panic!("uhid_nodes[{i}] must be object in {ctx}"));
            let nctx = format!("{ctx} uhid_nodes[{i}]");
            BtMockUhidNodeSpec {
                name: obj_req_str(obj, "name", &nctx).to_string(),
                uniq: obj_opt_str(obj, "uniq", &nctx).map(str::to_string),
                phys: obj_opt_str(obj, "phys", &nctx).map(str::to_string),
                sysfs_path: obj_req_str(obj, "sysfs_path", &nctx).to_string(),
            }
        })
        .collect()
}

pub fn load_app_replay_steps(relative_path: &str) -> Vec<AppReplayStep> {
    let text = replay_text(relative_path);
    assert!(
        !text.contains('\r'),
        "app replay file {relative_path:?} must use LF line endings"
    );

    let mut steps = Vec::new();
    let mut prev_seq: Option<u64> = None;

    for (line_idx, raw_line) in text.lines().enumerate() {
        if raw_line.trim().is_empty() {
            continue;
        }
        let ctx = format!("{relative_path}:{}", line_idx + 1);
        let obj = parse_json_object_line(raw_line)
            .unwrap_or_else(|err| panic!("invalid JSONL in {ctx}: {err}"));

        let seq_raw = obj_req_i64(&obj, "seq", &ctx);
        let seq = u64::try_from(seq_raw)
            .unwrap_or_else(|_| panic!("seq must be non-negative in {ctx}: {seq_raw}"));
        if let Some(prev) = prev_seq {
            assert!(
                seq > prev,
                "seq must be strictly increasing in {ctx}: {seq} <= {prev}"
            );
        }
        prev_seq = Some(seq);

        let op_name = obj_req_str(&obj, "op", &ctx);
        let op = match op_name {
            "new_session" => AppReplayOp::NewSession {
                label: obj_req_str(&obj, "label", &ctx).to_string(),
                display_sentinel: obj_opt_i64(&obj, "display_sentinel", &ctx).map(|v| {
                    u8::try_from(v).unwrap_or_else(|_| panic!("invalid display_sentinel in {ctx}"))
                }),
                bt_last_mac: obj_opt_str(&obj, "bt_last_mac", &ctx).map(str::to_string),
                bt_last_name: obj_opt_str(&obj, "bt_last_name", &ctx).map(str::to_string),
                last_draft_id: obj_opt_str(&obj, "last_draft_id", &ctx).map(str::to_string),
                seed_files: parse_seed_files(&obj, &ctx),
                bt_devices: parse_bt_devices(&obj, &ctx),
                uhid_nodes: parse_uhid_nodes(&obj, &ctx),
            },
            "set_bt_mock" => AppReplayOp::SetBtMock {
                devices: parse_bt_devices(&obj, &ctx),
                uhid_nodes: parse_uhid_nodes(&obj, &ctx),
            },
            "push_display_results" => AppReplayOp::PushDisplayResults {
                results: obj_opt_str_list(&obj, "results", &ctx),
            },
            "take_display_calls" => AppReplayOp::TakeDisplayCalls {
                save_as: obj_opt_str(&obj, "save_as", &ctx).map(str::to_string),
            },
            "fill_display_panel" => {
                let value = u8::try_from(obj_req_i64(&obj, "value", &ctx))
                    .unwrap_or_else(|_| panic!("invalid panel fill value in {ctx}"));
                AppReplayOp::FillDisplayPanel { value }
            }
            "snapshot_display_panel" => AppReplayOp::SnapshotDisplayPanel {
                name: obj_req_str(&obj, "name", &ctx).to_string(),
            },
            "invalidate_display_state" => AppReplayOp::InvalidateDisplayState,
            "render_and_flush" => AppReplayOp::RenderAndFlush {
                mode: obj_req_str(&obj, "mode", &ctx).to_string(),
            },
            "trigger_two_disjoint_dirty_regions" => AppReplayOp::TriggerTwoDisjointDirtyRegions,
            "advance_time" => {
                let ms = u64::try_from(obj_req_i64(&obj, "ms", &ctx))
                    .unwrap_or_else(|_| panic!("invalid ms in {ctx}"));
                AppReplayOp::AdvanceTime { ms }
            }
            "tick_timers" => AppReplayOp::TickTimers {
                expect_mode: obj_opt_str(&obj, "expect_mode", &ctx).map(str::to_string),
            },
            "init_pairing_recorder" => AppReplayOp::InitPairingRecorder,
            "show_pairing_prompt" => AppReplayOp::ShowPairingPrompt {
                fixture: obj_req_str(&obj, "fixture", &ctx).to_string(),
                kind: obj_req_str(&obj, "kind", &ctx).to_string(),
            },
            "handle_key" => AppReplayOp::HandleKey {
                key: obj_req_str(&obj, "key", &ctx).to_string(),
                shift: obj_opt_bool(&obj, "shift", &ctx).unwrap_or(false),
                ctrl: obj_opt_bool(&obj, "ctrl", &ctx).unwrap_or(false),
                alt: obj_opt_bool(&obj, "alt", &ctx).unwrap_or(false),
                expect_mode: obj_opt_str(&obj, "expect_mode", &ctx).map(str::to_string),
            },
            "handle_touch_logical" => AppReplayOp::HandleTouchLogical {
                lx: obj_req_i64(&obj, "lx", &ctx),
                ly: obj_req_i64(&obj, "ly", &ctx),
                expect_mode: obj_opt_str(&obj, "expect_mode", &ctx).map(str::to_string),
            },
            "apply_menu_action" => AppReplayOp::ApplyMenuAction {
                action: obj_req_str(&obj, "action", &ctx).to_string(),
                arg_str: obj_opt_str(&obj, "arg_str", &ctx).map(str::to_string),
                arg_int: obj_opt_i64(&obj, "arg_int", &ctx),
                arg_bool: obj_opt_bool(&obj, "arg_bool", &ctx),
                expect_mode: obj_opt_str(&obj, "expect_mode", &ctx).map(str::to_string),
            },
            "set_menu_state" => AppReplayOp::SetMenuState {
                menu_open: obj_opt_bool(&obj, "menu_open", &ctx),
                active_tab: obj_opt_str(&obj, "active_tab", &ctx).map(str::to_string),
            },
            "keyboard_lifecycle" => AppReplayOp::KeyboardLifecycle {
                active_name: obj_opt_str(&obj, "active_name", &ctx).map(str::to_string),
                lifecycle: obj_req_str(&obj, "lifecycle", &ctx).to_string(),
                expect_mode: obj_opt_str(&obj, "expect_mode", &ctx).map(str::to_string),
            },
            "wait_bt_refresh_calls" => AppReplayOp::WaitBtRefreshCalls {
                min_calls: usize::try_from(obj_req_i64(&obj, "min_calls", &ctx))
                    .unwrap_or_else(|_| panic!("invalid min_calls in {ctx}")),
                timeout_ms: u64::try_from(obj_opt_i64(&obj, "timeout_ms", &ctx).unwrap_or(1000))
                    .unwrap_or_else(|_| panic!("invalid timeout_ms in {ctx}")),
            },
            "sleep_ms" => AppReplayOp::SleepMs {
                ms: u64::try_from(obj_req_i64(&obj, "ms", &ctx))
                    .unwrap_or_else(|_| panic!("invalid ms in {ctx}")),
            },
            "tick_until_bt_mac" => AppReplayOp::TickUntilBtMac {
                mac: obj_req_str(&obj, "mac", &ctx).to_string(),
                timeout_ms: u64::try_from(obj_opt_i64(&obj, "timeout_ms", &ctx).unwrap_or(2000))
                    .unwrap_or_else(|_| panic!("invalid timeout_ms in {ctx}")),
            },
            "insert_text" => AppReplayOp::InsertText {
                text: obj_req_str(&obj, "text", &ctx).to_string(),
                mark_dirty: obj_opt_bool(&obj, "mark_dirty", &ctx).unwrap_or(true),
            },
            "undo_doc" => AppReplayOp::UndoDoc {
                mark_dirty: obj_opt_bool(&obj, "mark_dirty", &ctx).unwrap_or(true),
            },
            "record_learning" => AppReplayOp::RecordLearning {
                yomi: obj_req_str(&obj, "yomi", &ctx).to_string(),
                surface: obj_req_str(&obj, "surface", &ctx).to_string(),
            },
            "flush_and_save" => AppReplayOp::FlushAndSave {
                show_notice: obj_opt_bool(&obj, "show_notice", &ctx).unwrap_or(false),
                expect_manuscript_saved: obj_opt_bool(&obj, "expect_manuscript_saved", &ctx),
            },
            "save_draft_direct" => AppReplayOp::SaveDraftDirect {
                draft_id: obj_req_str(&obj, "draft_id", &ctx).to_string(),
                content: obj_req_str(&obj, "content", &ctx).to_string(),
            },
            "block_path_with_dir" => AppReplayOp::BlockPathWithDir {
                target: obj_req_str(&obj, "target", &ctx).to_string(),
            },
            "accept_recovery" => AppReplayOp::AcceptRecovery {
                expect_ok: obj_opt_bool(&obj, "expect_ok", &ctx).unwrap_or(true),
            },
            "defer_recovery" => AppReplayOp::DeferRecovery,
            "assert_app" => AppReplayOp::AssertApp {
                check: obj_req_str(&obj, "check", &ctx).to_string(),
                expected_str: obj_opt_str(&obj, "expected_str", &ctx).map(str::to_string),
                expected_int: obj_opt_i64(&obj, "expected_int", &ctx),
                expected_bool: obj_opt_bool(&obj, "expected_bool", &ctx),
                expected_list: obj_opt_str_list(&obj, "expected_list", &ctx),
            },
            other => panic!("unknown app replay op {other:?} in {ctx}"),
        };

        steps.push(AppReplayStep { seq, op });
    }

    assert!(
        !steps.is_empty(),
        "app replay file {relative_path:?} produced zero steps"
    );
    steps
}
