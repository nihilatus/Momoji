use momoji::app::{RefreshMode, WriterApp, WriterAppDeps};
use momoji::bluetooth::{
    BluetoothBackend, BluetoothService, BtStatusSnapshot, ConnectOutcome, PairingUiAction,
};
use momoji::config::AppConfig;
use momoji::display::{DisplayBackend, DisplayError, DrawGrayRequest, Waveform};
use momoji::hardware::{DeviceState, HardwareBackend};
use momoji::ime::{
    EmptyKkcDictionary, JapaneseImeController, UserDictionaryStore, ViterbiKkcEngine,
};
use momoji::input::KeyboardLifecycle;
use momoji::kernel::{
    BtDeviceRow, BtErrorKind, PairingPrompt, PairingPromptKind, PairingSummaryKind,
};
use momoji::kernel::{HardwareKeyStroke, KeyCode, SysfsKeyboardNode};
use momoji::render::dirty_rect::NativeDirtyRect;
use momoji::render::{logical_to_native_touch, SwashFontEngine};
use momoji::ui::{MenuTab, MenuTouchAction};
use momoji::writer::{DraftRepository, RecoveryKind};
use momoji_test_support::app_replay::{load_app_replay_steps, AppReplayOp};
use momoji_test_support::TestSandbox;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
struct RecordedDrawCall {
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    waveform: Waveform,
    is_flashing: bool,
}

struct RecordingDisplay {
    width: usize,
    height: usize,
    panel_pixels: RefCell<Vec<u8>>,
    scripted_results: RefCell<VecDeque<Result<(), DisplayError>>>,
    calls: RefCell<Vec<RecordedDrawCall>>,
    wait_calls: Cell<usize>,
}

impl RecordingDisplay {
    fn new(width: usize, height: usize, sentinel: u8) -> Self {
        Self {
            width,
            height,
            panel_pixels: RefCell::new(vec![sentinel; width * height]),
            scripted_results: RefCell::new(VecDeque::new()),
            calls: RefCell::new(Vec::new()),
            wait_calls: Cell::new(0),
        }
    }

    fn push_results(&self, results: impl IntoIterator<Item = Result<(), DisplayError>>) {
        self.scripted_results.borrow_mut().extend(results);
    }

    fn take_calls(&self) -> Vec<RecordedDrawCall> {
        std::mem::take(&mut *self.calls.borrow_mut())
    }

    fn panel_pixels(&self) -> Vec<u8> {
        self.panel_pixels.borrow().clone()
    }

    fn fill_panel(&self, value: u8) {
        self.panel_pixels.borrow_mut().fill(value);
    }

    fn wait_calls(&self) -> usize {
        self.wait_calls.get()
    }
}

impl DisplayBackend for RecordingDisplay {
    fn width(&self) -> u16 {
        self.width as u16
    }

    fn height(&self) -> u16 {
        self.height as u16
    }

    fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        let DrawGrayRequest {
            data,
            width,
            height,
            x,
            y,
            waveform,
            is_flashing,
        } = req;
        self.calls.borrow_mut().push(RecordedDrawCall {
            x,
            y,
            w: width,
            h: height,
            waveform,
            is_flashing,
        });
        let outcome = self
            .scripted_results
            .borrow_mut()
            .pop_front()
            .unwrap_or(Ok(()));
        outcome?;

        let w = usize::from(width);
        let h = usize::from(height);
        let x0 = usize::from(x);
        let y0 = usize::from(y);
        assert!(x0 + w <= self.width);
        assert!(y0 + h <= self.height);
        assert!(data.len() >= w * h);
        let mut panel = self.panel_pixels.borrow_mut();
        for row in 0..h {
            let dst_start = (y0 + row) * self.width + x0;
            let src_start = row * w;
            panel[dst_start..dst_start + w].copy_from_slice(&data[src_start..src_start + w]);
        }
        Ok(())
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        self.wait_calls.set(self.wait_calls.get() + 1);
        Ok(())
    }
}

#[derive(Default)]
struct MockBtShared {
    refresh_calls: AtomicUsize,
    devices: Mutex<Vec<BtDeviceRow>>,
    uhid_nodes: Mutex<Vec<SysfsKeyboardNode>>,
}

struct MockBtBackend {
    shared: Arc<MockBtShared>,
}

impl BluetoothBackend for MockBtBackend {
    fn refresh_status(&mut self) -> BtStatusSnapshot {
        self.shared.refresh_calls.fetch_add(1, Ordering::SeqCst);
        BtStatusSnapshot {
            powered: true,
            devices: self.shared.devices.lock().unwrap().clone(),
            ..BtStatusSnapshot::default()
        }
    }

    fn set_powered(&mut self, _: bool) -> Result<(), BtErrorKind> {
        Ok(())
    }

    fn set_scanning(&mut self, _: bool) -> Result<(), BtErrorKind> {
        Ok(())
    }

    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, BtErrorKind> {
        Ok(ConnectOutcome {
            mac: mac.to_string(),
            name: None,
            paired: false,
        })
    }

    fn disconnect_device(&mut self, _: &str) -> Result<(), BtErrorKind> {
        Ok(())
    }
}

struct MockHardware {
    state: DeviceState,
}

impl Default for MockHardware {
    fn default() -> Self {
        Self {
            state: DeviceState {
                brightness: 0,
                warmth: 0,
                battery_pct: 100,
                has_brightness: false,
                has_warmth: false,
                is_charging: true,
            },
        }
    }
}

impl HardwareBackend for MockHardware {
    fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
        if let Some(b) = brightness {
            self.state.brightness = b.min(100);
        }
        if let Some(w) = warmth {
            self.state.warmth = w.min(100);
        }
    }

    fn read_state(&mut self) -> DeviceState {
        self.state
    }
}

struct AppReplaySession {
    app: WriterApp,
    fb: RecordingDisplay,
    hw: MockHardware,
    bt_shared: Arc<MockBtShared>,
    sandbox: TestSandbox,
    saved_calls: HashMap<String, Vec<RecordedDrawCall>>,
    panel_snapshots: HashMap<String, Vec<u8>>,
    pairing_actions: Option<Arc<Mutex<Vec<PairingUiAction>>>>,
    last_prompt_id: Option<u64>,
}

impl Drop for AppReplaySession {
    fn drop(&mut self) {
        self.app.bt_mut().shutdown(Duration::from_secs(2));
    }
}

fn parse_refresh_mode(s: &str) -> RefreshMode {
    match s {
        "None" => RefreshMode::None,
        "FastDu" => RefreshMode::FastDu,
        "QualityGc16" => RefreshMode::QualityGc16,
        "ForceFull" => RefreshMode::ForceFull,
        other => panic!("unknown RefreshMode {other:?}"),
    }
}

fn parse_waveform(s: &str) -> Waveform {
    match s {
        "Gc16" => Waveform::Gc16,
        "Du" => Waveform::Du,
        "A2" => Waveform::A2,
        "Auto" => Waveform::Auto,
        other => panic!("unknown Waveform {other:?}"),
    }
}

fn parse_display_error(s: &str) -> Result<(), DisplayError> {
    match s {
        "Ok" => Ok(()),
        "EBUSY" => Err(DisplayError::Os(libc::EBUSY)),
        "EAGAIN" => Err(DisplayError::Os(libc::EAGAIN)),
        "EIO" => Err(DisplayError::Os(libc::EIO)),
        other => panic!("unknown display result {other:?}"),
    }
}

fn parse_key_code(s: &str) -> KeyCode {
    match s {
        "A" => KeyCode::A,
        "Space" => KeyCode::Space,
        "Enter" => KeyCode::Enter,
        "Escape" => KeyCode::Escape,
        other => panic!("unsupported key code in app replay: {other:?}"),
    }
}

fn parse_menu_tab(s: &str) -> MenuTab {
    match s {
        "Basic" => MenuTab::Basic,
        "Text" => MenuTab::Text,
        "Input" => MenuTab::Input,
        "Draft" => MenuTab::Draft,
        "Bluetooth" => MenuTab::Bluetooth,
        other => panic!("unknown MenuTab {other:?}"),
    }
}

fn parse_lifecycle(s: &str) -> KeyboardLifecycle {
    match s {
        "ReaderAttached" => KeyboardLifecycle::ReaderAttached,
        "InputObserved" => KeyboardLifecycle::InputObserved,
        "Disconnected" => KeyboardLifecycle::Disconnected,
        other => panic!("unknown KeyboardLifecycle {other:?}"),
    }
}

fn parse_pairing_kind(s: &str) -> PairingPromptKind {
    match s {
        "ConfirmPasskey" => PairingPromptKind::ConfirmPasskey,
        "EnterOnKeyboard" => PairingPromptKind::EnterOnKeyboard,
        "Authorizing" => PairingPromptKind::Authorizing,
        other => panic!("unknown PairingPromptKind {other:?}"),
    }
}

fn build_menu_action(
    action: &str,
    arg_str: Option<&str>,
    arg_int: Option<i64>,
    arg_bool: Option<bool>,
) -> MenuTouchAction {
    match action {
        "SetNativeImeMode" | "SetJapaneseMode" => {
            MenuTouchAction::SetNativeImeMode(arg_bool.expect("SetNativeImeMode requires arg_bool"))
        }
        "SetFontSize" => MenuTouchAction::SetFontSize(
            u16::try_from(arg_int.expect("SetFontSize requires arg_int")).unwrap(),
        ),
        "SelectDraft" => {
            MenuTouchAction::SelectDraft(arg_str.expect("SelectDraft requires arg_str").to_string())
        }
        "SaveCurrentDraft" => MenuTouchAction::SaveCurrentDraft,
        "CreateNewDraft" => MenuTouchAction::CreateNewDraft,
        "ConfirmExit" => MenuTouchAction::ConfirmExit,
        other => panic!("unsupported MenuTouchAction in app replay: {other:?}"),
    }
}

fn run_app_replay(relative_path: &str) {
    let steps = load_app_replay_steps(relative_path);
    let mut sess: Option<AppReplaySession> = None;

    for step in steps {
        match step.op {
            AppReplayOp::NewSession {
                label,
                display_sentinel,
                bt_last_mac,
                bt_last_name,
                last_draft_id,
                seed_files,
                bt_devices,
                uhid_nodes,
            } => {
                // Drop previous session first so its Bluetooth thread shuts down cleanly
                // before creating the next isolated TestSandbox.
                drop(sess.take());
                let sandbox = TestSandbox::new(&format!("app_replay_{label}"));
                for (rel_path, content) in seed_files {
                    sandbox.write_text(&rel_path, &content);
                }

                let root = sandbox.root();
                let user_store = UserDictionaryStore::open(&root.join("dict"));
                let ime = JapaneseImeController::new(ViterbiKkcEngine::new(
                    Box::new(EmptyKkcDictionary),
                    user_store,
                ));

                let bt_shared = Arc::new(MockBtShared {
                    refresh_calls: AtomicUsize::new(0),
                    devices: Mutex::new(
                        bt_devices
                            .into_iter()
                            .map(|d| BtDeviceRow {
                                mac: d.mac,
                                name: d.name,
                                paired: d.paired,
                                connected: d.connected,
                                is_hid_candidate: d.is_hid_candidate,
                                is_keyboard_hint: d.is_keyboard_hint,
                            })
                            .collect(),
                    ),
                    uhid_nodes: Mutex::new(
                        uhid_nodes
                            .into_iter()
                            .map(|n| SysfsKeyboardNode {
                                name: n.name,
                                uniq: n.uniq,
                                phys: n.phys,
                                sysfs_path: PathBuf::from(n.sysfs_path),
                            })
                            .collect(),
                    ),
                });
                let nodes_provider = Arc::clone(&bt_shared);
                let bt = BluetoothService::spawn_with_keyboard_nodes(
                    Box::new(MockBtBackend {
                        shared: Arc::clone(&bt_shared),
                    }),
                    move || nodes_provider.uhid_nodes.lock().unwrap().clone(),
                );

                let hw = MockHardware::default();
                let config = AppConfig {
                    bt_last_mac,
                    bt_last_name,
                    last_draft_id,
                    ..AppConfig::default()
                };
                let mut app = WriterApp::new(WriterAppDeps {
                    config,
                    config_path: root.join("momoji.conf"),
                    ime: Box::new(ime),
                    lexicon: std::sync::Arc::new(momoji::lexicon::CompositeLexicon::static_only()),
                    drafts: DraftRepository::open(root.join("drafts")),
                    fonts: SwashFontEngine::empty(),
                    bt,
                    device_state: hw.state,
                    native_w: 600,
                    native_h: 800,
                });
                // Frozen base clock: virtual-time boundaries (display
                // retry backoff, autosave gates) must depend only on
                // `advance_time` steps, never on real time leaking
                // between replay steps under load.
                app.freeze_sim_clock();
                let fb = RecordingDisplay::new(600, 800, display_sentinel.unwrap_or(0xFF));
                sess = Some(AppReplaySession {
                    app,
                    fb,
                    hw,
                    bt_shared,
                    sandbox,
                    saved_calls: HashMap::new(),
                    panel_snapshots: HashMap::new(),
                    pairing_actions: None,
                    last_prompt_id: None,
                });
            }
            other => {
                let s = sess.as_mut().expect("session must be initialized first");
                match other {
                    AppReplayOp::NewSession { .. } => unreachable!(),
                    AppReplayOp::SetBtMock {
                        devices,
                        uhid_nodes,
                    } => {
                        *s.bt_shared.devices.lock().unwrap() = devices
                            .into_iter()
                            .map(|d| BtDeviceRow {
                                mac: d.mac,
                                name: d.name,
                                paired: d.paired,
                                connected: d.connected,
                                is_hid_candidate: d.is_hid_candidate,
                                is_keyboard_hint: d.is_keyboard_hint,
                            })
                            .collect();
                        *s.bt_shared.uhid_nodes.lock().unwrap() = uhid_nodes
                            .into_iter()
                            .map(|n| SysfsKeyboardNode {
                                name: n.name,
                                uniq: n.uniq,
                                phys: n.phys,
                                sysfs_path: PathBuf::from(n.sysfs_path),
                            })
                            .collect();
                    }
                    AppReplayOp::PushDisplayResults { results } => {
                        s.fb.push_results(results.iter().map(|r| parse_display_error(r)));
                    }
                    AppReplayOp::TakeDisplayCalls { save_as } => {
                        let calls = s.fb.take_calls();
                        if let Some(name) = save_as {
                            s.saved_calls.insert(name, calls);
                        }
                    }
                    AppReplayOp::FillDisplayPanel { value } => {
                        s.fb.fill_panel(value);
                    }
                    AppReplayOp::SnapshotDisplayPanel { name } => {
                        s.panel_snapshots.insert(name, s.fb.panel_pixels());
                    }
                    AppReplayOp::InvalidateDisplayState => {
                        s.app.invalidate_display_state();
                    }
                    AppReplayOp::RenderAndFlush { mode } => {
                        s.app.render_and_flush(&s.fb, parse_refresh_mode(&mode));
                    }
                    AppReplayOp::TriggerTwoDisjointDirtyRegions => {
                        s.app
                            .handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
                        s.app
                            .handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
                        s.app
                            .handle_key_stroke(HardwareKeyStroke::simple(KeyCode::Space));
                    }
                    AppReplayOp::AdvanceTime { ms } => {
                        s.app.advance_virtual_time(Duration::from_millis(ms));
                    }
                    AppReplayOp::TickTimers { expect_mode } => {
                        let actual = s.app.tick_timers();
                        if let Some(exp) = expect_mode {
                            assert_eq!(actual, parse_refresh_mode(&exp), "seq {}", step.seq);
                        }
                    }
                    AppReplayOp::InitPairingRecorder => {
                        let actions: Arc<Mutex<Vec<PairingUiAction>>> =
                            Arc::new(Mutex::new(Vec::new()));
                        let actions_cb = Arc::clone(&actions);
                        s.app
                            .bt()
                            .pairing_sink()
                            .set_responder(Arc::new(move |act| {
                                actions_cb.lock().unwrap().push(act);
                            }));
                        s.pairing_actions = Some(actions);
                    }
                    AppReplayOp::ShowPairingPrompt { fixture, kind } => {
                        let sink = s.app.bt().pairing_sink();
                        let prompt_id = sink.next_prompt_id();
                        let fx = momoji_test_support::pairing_prompt(&fixture);
                        sink.show(PairingPrompt {
                            id: prompt_id,
                            kind: parse_pairing_kind(&kind),
                            device_mac: fx.device_mac,
                            device_name: fx.device_name,
                            code: fx.code,
                            entered: fx.entered,
                            summary: PairingSummaryKind::Custom(fx.summary),
                            confirmed_by_user: false,
                        });
                        s.last_prompt_id = Some(prompt_id);
                    }
                    AppReplayOp::HandleKey {
                        key,
                        shift,
                        ctrl,
                        alt,
                        expect_mode,
                    } => {
                        let actual = s.app.handle_key_stroke(HardwareKeyStroke::with_mods(
                            parse_key_code(&key),
                            shift,
                            ctrl,
                            alt,
                        ));
                        if let Some(exp) = expect_mode {
                            assert_eq!(actual, parse_refresh_mode(&exp), "seq {}", step.seq);
                        }
                    }
                    AppReplayOp::HandleTouchLogical {
                        lx,
                        ly,
                        expect_mode,
                    } => {
                        let (nw, nh) = s.app.native_size();
                        let (nx, ny) = logical_to_native_touch(
                            s.app.config().orientation,
                            nw as u16,
                            nh as u16,
                            lx as f32,
                            ly as f32,
                        );
                        let actual = s.app.handle_touch_tap(nx, ny, &mut s.hw);
                        if let Some(exp) = expect_mode {
                            assert_eq!(actual, parse_refresh_mode(&exp), "seq {}", step.seq);
                        }
                    }
                    AppReplayOp::ApplyMenuAction {
                        action,
                        arg_str,
                        arg_int,
                        arg_bool,
                        expect_mode,
                    } => {
                        let menu_action =
                            build_menu_action(&action, arg_str.as_deref(), arg_int, arg_bool);
                        let actual = s.app.apply_menu_action(menu_action, &mut s.hw);
                        if let Some(exp) = expect_mode {
                            assert_eq!(actual, parse_refresh_mode(&exp), "seq {}", step.seq);
                        }
                    }
                    AppReplayOp::SetMenuState {
                        menu_open,
                        active_tab,
                    } => {
                        if let Some(open) = menu_open {
                            s.app.set_menu_open(open);
                        }
                        if let Some(tab) = active_tab {
                            s.app.set_active_tab(parse_menu_tab(&tab));
                        }
                    }
                    AppReplayOp::KeyboardLifecycle {
                        active_name,
                        lifecycle,
                        expect_mode,
                    } => {
                        let actual = s.app.handle_keyboard_lifecycle_changed(
                            active_name,
                            parse_lifecycle(&lifecycle),
                        );
                        if let Some(exp) = expect_mode {
                            assert_eq!(actual, parse_refresh_mode(&exp), "seq {}", step.seq);
                        }
                    }
                    AppReplayOp::WaitBtRefreshCalls {
                        min_calls,
                        timeout_ms,
                    } => {
                        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                        while Instant::now() < deadline
                            && s.bt_shared.refresh_calls.load(Ordering::SeqCst) < min_calls
                        {
                            thread::sleep(Duration::from_millis(10));
                        }
                        assert!(
                            s.bt_shared.refresh_calls.load(Ordering::SeqCst) >= min_calls,
                            "seq {}: timed out waiting for {} BT refresh calls",
                            step.seq,
                            min_calls
                        );
                    }
                    AppReplayOp::SleepMs { ms } => {
                        thread::sleep(Duration::from_millis(ms));
                    }
                    AppReplayOp::TickUntilBtMac { mac, timeout_ms } => {
                        let deadline = Instant::now() + Duration::from_millis(timeout_ms);
                        while Instant::now() < deadline
                            && s.app.config().bt_last_mac.as_deref() != Some(mac.as_str())
                        {
                            let _ = s.app.tick_timers();
                            thread::sleep(Duration::from_millis(10));
                        }
                        assert_eq!(
                            s.app.config().bt_last_mac.as_deref(),
                            Some(mac.as_str()),
                            "seq {}: timed out waiting for bt_last_mac={:?}",
                            step.seq,
                            mac
                        );
                    }
                    AppReplayOp::InsertText { text, mark_dirty } => {
                        s.app.doc_buffer_mut().insert(&text);
                        if mark_dirty {
                            s.app.mark_doc_dirty();
                        }
                    }
                    AppReplayOp::UndoDoc { mark_dirty } => {
                        assert!(
                            s.app.doc_buffer_mut().undo(),
                            "seq {}: undo failed",
                            step.seq
                        );
                        if mark_dirty {
                            s.app.mark_doc_dirty();
                        }
                    }
                    AppReplayOp::RecordLearning { yomi, surface } => {
                        s.app
                            .ime_mut()
                            .learning_store_mut()
                            .expect("learning store")
                            .record_selection(&yomi, &surface);
                    }
                    AppReplayOp::FlushAndSave {
                        show_notice,
                        expect_manuscript_saved,
                    } => {
                        let res = s.app.flush_and_save_draft_result(show_notice);
                        if let Some(exp) = expect_manuscript_saved {
                            assert_eq!(res.manuscript_saved(), exp, "seq {}", step.seq);
                        }
                    }
                    AppReplayOp::SaveDraftDirect { draft_id, content } => {
                        s.app.drafts_mut().save_draft(&draft_id, &content).unwrap();
                    }
                    AppReplayOp::BlockPathWithDir { target } => {
                        let path = match target.as_str() {
                            "config_path" => s.app.config_path().to_path_buf(),
                            "learned_freq" => s.sandbox.path("dict/learned_freq.tsv"),
                            "current_draft_tmp_save" => s
                                .sandbox
                                .path(&format!("drafts/{}.tmp.save", s.app.current_draft_id())),
                            other => panic!("unknown block target {other:?}"),
                        };
                        fs::create_dir_all(&path).unwrap();
                    }
                    AppReplayOp::AcceptRecovery { expect_ok } => {
                        assert_eq!(
                            s.app.accept_current_recovery(),
                            expect_ok,
                            "seq {}",
                            step.seq
                        );
                    }
                    AppReplayOp::DeferRecovery => {
                        s.app.defer_current_recovery();
                    }
                    AppReplayOp::AssertApp {
                        check,
                        expected_str,
                        expected_int,
                        expected_bool,
                        expected_list,
                    } => {
                        assert_app_state(
                            s,
                            step.seq,
                            &check,
                            expected_str.as_deref(),
                            expected_int,
                            expected_bool,
                            &expected_list,
                        );
                    }
                }
            }
        }
    }
}

fn assert_app_state(
    s: &AppReplaySession,
    seq: u64,
    check: &str,
    expected_str: Option<&str>,
    expected_int: Option<i64>,
    expected_bool: Option<bool>,
    expected_list: &[String],
) {
    let (native_w, native_h) = s.app.native_size();
    match check {
        "captured_call_count" => {
            let name = expected_str.unwrap();
            let count = usize::try_from(expected_int.unwrap()).unwrap();
            assert_eq!(s.saved_calls[name].len(), count, "seq {seq}");
        }
        "captured_call_full_flashing_gc16" => {
            let name = expected_str.unwrap();
            let calls = &s.saved_calls[name];
            assert_eq!(calls.len(), 1, "seq {seq}");
            assert_eq!(
                calls[0],
                RecordedDrawCall {
                    x: 0,
                    y: 0,
                    w: native_w as u16,
                    h: native_h as u16,
                    waveform: Waveform::Gc16,
                    is_flashing: true,
                },
                "seq {seq}"
            );
        }
        "captured_calls_eq" => {
            let lhs = expected_str.unwrap();
            let rhs = expected_list.first().unwrap();
            assert_eq!(s.saved_calls[lhs], s.saved_calls[rhs], "seq {seq}");
        }
        "captured_calls_all_partial_waveform" => {
            let name = expected_str.unwrap();
            let wf = parse_waveform(expected_list.first().unwrap());
            let calls = &s.saved_calls[name];
            assert!(!calls.is_empty(), "seq {seq}");
            assert!(
                calls.iter().all(|c| !c.is_flashing && c.waveform == wf),
                "seq {seq}: {calls:?}"
            );
        }
        "captured_rect_committed" | "captured_rect_uncommitted" => {
            let name = expected_str.unwrap();
            let idx = usize::try_from(expected_int.unwrap()).unwrap();
            let call = &s.saved_calls[name][idx];
            let rect = NativeDirtyRect {
                x: call.x,
                y: call.y,
                w: call.w,
                h: call.h,
            };
            let committed = check == "captured_rect_committed";
            let sub = rect.extract_pixels(s.app.submitted_native_gray(), native_w);
            let ren = rect.extract_pixels(s.app.rendered_native_gray(), native_w);
            let pan = rect.extract_pixels(&s.fb.panel_pixels(), native_w);
            if committed {
                assert_eq!(sub, ren, "seq {seq}");
                assert_eq!(pan, ren, "seq {seq}");
            } else {
                assert_ne!(sub, ren, "seq {seq}");
                assert_ne!(pan, ren, "seq {seq}");
            }
        }
        "captured_call_eq_index" => {
            let lhs = expected_str.unwrap();
            let rhs = expected_list.first().unwrap();
            let idx = usize::try_from(expected_int.unwrap()).unwrap();
            assert_eq!(
                s.saved_calls[lhs],
                vec![s.saved_calls[rhs][idx].clone()],
                "seq {seq}"
            );
        }
        "needs_full_refresh" => {
            assert_eq!(
                s.app.needs_full_refresh(),
                expected_bool.unwrap(),
                "seq {seq}"
            );
        }
        "pending_retry_mode" => {
            assert_eq!(
                s.app.pending_retry_mode(),
                parse_refresh_mode(expected_str.unwrap()),
                "seq {seq}"
            );
        }
        "panel_all" => {
            let val = u8::try_from(expected_int.unwrap()).unwrap();
            assert!(s.fb.panel_pixels().iter().all(|&p| p == val), "seq {seq}");
        }
        "submitted_ne_rendered" => {
            assert_ne!(
                s.app.submitted_native_gray(),
                s.app.rendered_native_gray(),
                "seq {seq}"
            );
        }
        "panel_eq_rendered" => {
            assert_eq!(
                s.fb.panel_pixels(),
                s.app.rendered_native_gray(),
                "seq {seq}"
            );
        }
        "submitted_eq_rendered" => {
            assert_eq!(
                s.app.submitted_native_gray(),
                s.app.rendered_native_gray(),
                "seq {seq}"
            );
        }
        "panel_eq_snapshot" => {
            let snap = &s.panel_snapshots[expected_str.unwrap()];
            assert_eq!(&s.fb.panel_pixels(), snap, "seq {seq}");
        }
        "submitted_eq_snapshot" => {
            let snap = &s.panel_snapshots[expected_str.unwrap()];
            assert_eq!(s.app.submitted_native_gray(), snap.as_slice(), "seq {seq}");
        }
        "display_retry_attempts" => {
            let exp = usize::try_from(expected_int.unwrap()).unwrap();
            assert_eq!(s.app.display_retry_attempts(), exp, "seq {seq}");
        }
        "has_display_retry_scheduled" => {
            assert_eq!(
                s.app.has_display_retry_scheduled(),
                expected_bool.unwrap(),
                "seq {seq}"
            );
        }
        "wait_calls" => {
            let exp = usize::try_from(expected_int.unwrap()).unwrap();
            assert_eq!(s.fb.wait_calls(), exp, "seq {seq}");
        }
        "last_rendered_pairing_prompt_id_none" => {
            assert_eq!(s.app.last_rendered_pairing_prompt_id(), None, "seq {seq}");
        }
        "last_rendered_pairing_prompt_id_is_last" => {
            assert_eq!(
                s.app.last_rendered_pairing_prompt_id(),
                s.last_prompt_id,
                "seq {seq}"
            );
        }
        "pairing_actions" => {
            let prompt_id = s.last_prompt_id.expect("last_prompt_id missing");
            let expected: Vec<PairingUiAction> = expected_list
                .iter()
                .map(|kind| match kind.as_str() {
                    "Rendered" => PairingUiAction::Rendered { prompt_id },
                    "Confirm" => PairingUiAction::Confirm { prompt_id },
                    "Cancel" => PairingUiAction::Cancel { prompt_id },
                    other => panic!("unknown PairingUiAction {other:?}"),
                })
                .collect();
            let actual = s.pairing_actions.as_ref().unwrap().lock().unwrap();
            assert_eq!(actual.as_slice(), expected.as_slice(), "seq {seq}");
        }
        "bt_refresh_calls" => {
            let exp = usize::try_from(expected_int.unwrap()).unwrap();
            assert_eq!(
                s.bt_shared.refresh_calls.load(Ordering::SeqCst),
                exp,
                "seq {seq}"
            );
        }
        "bt_refresh_calls_min" => {
            let min = usize::try_from(expected_int.unwrap()).unwrap();
            assert!(
                s.bt_shared.refresh_calls.load(Ordering::SeqCst) >= min,
                "seq {seq}"
            );
        }
        "active_keyboard_name" => {
            assert_eq!(s.app.active_keyboard_name(), expected_str, "seq {seq}");
        }
        "active_keyboard_name_none" => {
            assert_eq!(s.app.active_keyboard_name(), None, "seq {seq}");
        }
        "status_notice" => {
            assert_eq!(s.app.status_notice(), expected_str, "seq {seq}");
        }
        "status_notice_contains" => {
            let needle = expected_str.unwrap();
            assert!(
                s.app.status_notice().is_some_and(|n| n.contains(needle)),
                "seq {seq}: expected status_notice containing {needle:?}, got {:?}",
                s.app.status_notice()
            );
        }
        "save_error_notice_none" => {
            assert_eq!(s.app.save_error_notice(), None, "seq {seq}");
        }
        "save_error_notice_contains" => {
            let needle = expected_str.unwrap();
            assert!(
                s.app
                    .save_error_notice()
                    .is_some_and(|n| n.contains(needle)),
                "seq {seq}: expected save_error_notice containing {needle:?}, got {:?}",
                s.app.save_error_notice()
            );
        }
        "bt_last_mac" => {
            assert_eq!(
                s.app.config().bt_last_mac.as_deref(),
                expected_str,
                "seq {seq}"
            );
        }
        "bt_last_name" => {
            assert_eq!(
                s.app.config().bt_last_name.as_deref(),
                expected_str,
                "seq {seq}"
            );
        }
        "menu_open" => {
            assert_eq!(s.app.menu_open(), expected_bool.unwrap(), "seq {seq}");
        }
        "doc_text" => {
            assert_eq!(
                s.app.doc_buffer().text(),
                expected_str.unwrap(),
                "seq {seq}"
            );
        }
        "has_active_pairing_prompt" => {
            assert_eq!(
                s.app.has_active_pairing_prompt(),
                expected_bool.unwrap(),
                "seq {seq}"
            );
        }
        "pairing_confirmed" => {
            assert_eq!(
                s.app
                    .bt()
                    .active_pairing_prompt()
                    .is_some_and(|p| p.confirmed_by_user),
                expected_bool.unwrap(),
                "seq {seq}"
            );
        }
        "config_dirty" => {
            assert_eq!(s.app.config_dirty(), expected_bool.unwrap(), "seq {seq}");
        }
        "doc_dirty" => {
            assert_eq!(s.app.doc_dirty(), expected_bool.unwrap(), "seq {seq}");
        }
        "learning_dirty" => {
            assert_eq!(
                s.app
                    .ime()
                    .learning_store()
                    .is_some_and(|store| store.is_learning_dirty()),
                expected_bool.unwrap(),
                "seq {seq}"
            );
        }
        "has_dirty_since" => {
            assert_eq!(s.app.has_dirty_since(), expected_bool.unwrap(), "seq {seq}");
        }
        "config_file_exists" => {
            assert_eq!(
                s.app.config_path().exists(),
                expected_bool.unwrap(),
                "seq {seq}"
            );
        }
        "config_contains" => {
            let needle = expected_str.unwrap();
            let text = fs::read_to_string(s.app.config_path()).unwrap();
            assert!(text.contains(needle), "seq {seq}: {text:?}");
        }
        "learned_freq_contains" => {
            let needle = expected_str.unwrap();
            let text = fs::read_to_string(s.sandbox.path("dict/learned_freq.tsv")).unwrap();
            assert!(text.contains(needle), "seq {seq}: {text:?}");
        }
        "current_draft_disk_text" => {
            let path = s
                .sandbox
                .path(&format!("drafts/{}", s.app.current_draft_id()));
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                expected_str.unwrap(),
                "seq {seq}"
            );
        }
        "current_draft_bak_exists" => {
            let bak = s
                .sandbox
                .path(&format!("drafts/{}.bak", s.app.current_draft_id()));
            assert_eq!(bak.exists(), expected_bool.unwrap(), "seq {seq}");
        }
        "draft_disk_text" => {
            let (draft_id, expected_content) = expected_str
                .unwrap()
                .split_once('=')
                .expect("draft_disk_text requires 'id=content'");
            let path = s.sandbox.path(&format!("drafts/{draft_id}"));
            assert_eq!(
                fs::read_to_string(path).unwrap(),
                expected_content,
                "seq {seq}"
            );
        }
        "current_draft_id" => {
            assert_eq!(s.app.current_draft_id(), expected_str.unwrap(), "seq {seq}");
        }
        "exit_requested" => {
            assert_eq!(s.app.exit_requested(), expected_bool.unwrap(), "seq {seq}");
        }
        "exit_save_failure_confirmed" => {
            assert_eq!(
                s.app.exit_save_failure_confirmed(),
                expected_bool.unwrap(),
                "seq {seq}"
            );
        }
        "has_pending_recovery" => {
            assert_eq!(
                s.app.has_pending_recovery(),
                expected_bool.unwrap(),
                "seq {seq}"
            );
        }
        "reopened_temp_recovery_for" => {
            let reopened = DraftRepository::open(s.sandbox.path("drafts"));
            let candidates = reopened.scan_recovery_candidates();
            assert_eq!(candidates.len(), 1, "seq {seq}");
            assert_eq!(candidates[0].draft_id, expected_str.unwrap(), "seq {seq}");
            assert_eq!(candidates[0].kind, RecoveryKind::TempFile, "seq {seq}");
        }
        other => panic!("unknown assert_app check {other:?} at seq {seq}"),
    }
}

#[test]
fn app_display_retry_and_recovery_replay() {
    run_app_replay("app_display_retry_and_recovery.jsonl");
}

#[test]
fn app_bt_lifecycle_adoption_replay() {
    run_app_replay("app_bt_lifecycle_adoption.jsonl");
}

#[test]
fn app_persistence_and_recovery_replay() {
    run_app_replay("app_persistence_and_recovery.jsonl");
}
