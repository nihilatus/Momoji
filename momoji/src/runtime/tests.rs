use super::board::kobo_clara_bw::{
    bt_suspend_ack_timeout_for, trim_tmp_log_if_needed, BT_SUSPEND_ACK_TIMEOUT,
    BT_SUSPEND_POWER_OFF_ACK_TIMEOUT, KOBO_CAPABILITIES,
};
use super::event_loop::{run_event_loop_with, EventLoopConfig};
use super::preflight::{
    resolve_base_dir_from_value, validate_required_assets, BaseDirRequirement, DEFAULT_BASE_DIR,
};
use super::shutdown::run_shutdown_with;
use super::sleep::{handle_soft_sleep_input_event, run_sleep_cycle_with};
use super::{schedule_startup_bluetooth, DeviceCapabilities, RuntimePlatform, RuntimeTimings};
use crate::app::{
    build_ime_controller_with_lexicon, load_composite_lexicon, ExitReason, WriterApp, WriterAppDeps,
};
use crate::bluetooth::{
    AutoReconnectOutcome, BluetoothBackend, BluetoothService, BtEvent, BtStatusSnapshot,
    ConnectOutcome,
};
use crate::config::AppConfig;
use crate::display::{DisplayBackend, DisplayError, DrawGrayRequest, Waveform};
use crate::hardware::{DeviceState, HardwareBackend};
use crate::ime::{EmptyKkcDictionary, UserDictionaryStore};
use crate::input::{InputEvent, KeyboardLifecycle};
use crate::kernel::{BtDeviceRow, HardwareKeyStroke, KeyCode, SysfsKeyboardNode};
use crate::render::SwashFontEngine;
use crate::sys_util;
use crate::writer::DraftRepository;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::env;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn temp_test_path(prefix: &str) -> PathBuf {
    env::temp_dir().join(format!(
        "{prefix}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn base_dir_policy_distinguishes_unset_empty_and_normal_paths() {
    assert_eq!(
        resolve_base_dir_from_value(None, BaseDirRequirement::DefaultAllowed),
        Ok(PathBuf::from(DEFAULT_BASE_DIR))
    );
    assert_eq!(
        resolve_base_dir_from_value(Some("relative/home"), BaseDirRequirement::DefaultAllowed),
        Ok(PathBuf::from("relative/home"))
    );
    for requirement in [
        BaseDirRequirement::DefaultAllowed,
        BaseDirRequirement::IsolatedWalProbe,
    ] {
        for empty in ["", "   "] {
            let error = resolve_base_dir_from_value(Some(empty), requirement)
                .expect_err("an explicitly empty home must not select production data");
            assert!(error.contains(sys_util::ENV_HOME), "{error}");
            assert!(error.contains("set but empty"), "{error}");
        }
    }
}

#[test]
fn wal_probe_base_dir_requires_an_isolated_absolute_path() {
    let unset = resolve_base_dir_from_value(None, BaseDirRequirement::IsolatedWalProbe)
        .expect_err("WAL probe must not use the production default");
    assert!(unset.contains(sys_util::ENV_HOME), "{unset}");
    assert!(unset.contains("isolated absolute"), "{unset}");

    let relative = resolve_base_dir_from_value(
        Some("tmp/momoji-acceptance"),
        BaseDirRequirement::IsolatedWalProbe,
    )
    .expect_err("WAL probe must require an absolute path");
    assert!(relative.contains("absolute"), "{relative}");

    let root = resolve_base_dir_from_value(Some("/"), BaseDirRequirement::IsolatedWalProbe)
        .expect_err("WAL probe must reject the filesystem root");
    assert!(root.contains("filesystem root"), "{root}");

    let isolated = PathBuf::from("/mnt/onboard/.adds/momoji-acceptance");
    assert_eq!(
        resolve_base_dir_from_value(
            Some("/mnt/onboard/.adds/./momoji-acceptance"),
            BaseDirRequirement::IsolatedWalProbe,
        ),
        Ok(isolated)
    );
}

#[test]
fn wal_probe_base_dir_rejects_production_and_descendants_after_normalization() {
    for production in [
        DEFAULT_BASE_DIR,
        "/mnt/onboard/.adds/momoji/acceptance",
        "/mnt/onboard/.adds/./momoji",
        "/mnt/onboard/.adds/momoji-acceptance/../momoji",
    ] {
        let error =
            resolve_base_dir_from_value(Some(production), BaseDirRequirement::IsolatedWalProbe)
                .expect_err("WAL probe must not write inside the production home");
        assert!(error.contains("production"), "{error}");
    }
}

#[test]
fn base_dir_resolution_uses_supplied_board_default() {
    use super::preflight::resolve_base_dir_from_value_with_default;

    let custom_default = "/var/momoji-board";
    assert_eq!(
        resolve_base_dir_from_value_with_default(
            None,
            BaseDirRequirement::DefaultAllowed,
            custom_default,
        ),
        Ok(PathBuf::from(custom_default))
    );
    let err = resolve_base_dir_from_value_with_default(
        Some("/var/momoji-board/sub"),
        BaseDirRequirement::IsolatedWalProbe,
        custom_default,
    )
    .expect_err("WAL probe must reject descendants of the board default base dir");
    assert!(err.contains("production"), "{err}");
    assert_eq!(
        resolve_base_dir_from_value_with_default(
            Some("/tmp/wal-probe"),
            BaseDirRequirement::IsolatedWalProbe,
            custom_default,
        ),
        Ok(PathBuf::from("/tmp/wal-probe"))
    );
}

#[test]
fn asset_preflight_rejects_missing_assets_without_touching_user_data() {
    let root = temp_test_path("momoji-asset-preflight");
    let drafts = root.join("drafts");
    let dict = root.join("dict");
    std::fs::create_dir_all(&drafts).unwrap();
    std::fs::create_dir_all(&dict).unwrap();
    std::fs::write(drafts.join("draft_1.txt"), "原稿").unwrap();
    std::fs::write(dict.join("user_dict.tsv"), "よみ\t単語\n").unwrap();
    std::fs::write(dict.join("learned_freq.tsv"), "よみ\t単語\t1\n").unwrap();

    let error = validate_required_assets(&root)
        .expect_err("empty production asset directories must fail preflight");
    assert!(error.to_string().contains("required font"));
    assert_eq!(
        std::fs::read_to_string(drafts.join("draft_1.txt")).unwrap(),
        "原稿"
    );
    assert_eq!(
        std::fs::read_to_string(dict.join("user_dict.tsv")).unwrap(),
        "よみ\t単語\n"
    );
    assert_eq!(
        std::fs::read_to_string(dict.join("learned_freq.tsv")).unwrap(),
        "よみ\t単語\t1\n"
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn trim_tmp_log_keeps_small_files_and_exact_tail_lines() {
    let path = temp_test_path("momoji-log-trim");
    std::fs::write(&path, "small\nfile\n").unwrap();
    trim_tmp_log_if_needed(&path, 100, 1).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "small\nfile\n");

    let contents = "line1\nline2\nline3\nline4\nline5\n";
    std::fs::write(&path, contents).unwrap();
    trim_tmp_log_if_needed(&path, 1, 3).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "line3\nline4\nline5\n"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn trim_tmp_log_handles_non_utf8_bytes() {
    let path = temp_test_path("momoji-log-trim-nonutf8");
    let mut contents = vec![0xFFu8, 0xFE];
    contents.extend_from_slice(b"broken\nline2\nline3\nline4\n");
    std::fs::write(&path, &contents).unwrap();
    trim_tmp_log_if_needed(&path, 1, 2).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"line3\nline4\n");

    let mut contents = vec![0xFFu8];
    contents.extend_from_slice(b"broken\nline2\npartial-tail");
    std::fs::write(&path, &contents).unwrap();
    trim_tmp_log_if_needed(&path, 1, 2).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"line2\npartial-tail");
    let _ = std::fs::remove_file(path);
}

#[test]
fn soft_sleep_tracks_keyboard_lifecycle_and_wakes_only_on_power_key() {
    let mut active_keyboard_name = None;

    assert!(!handle_soft_sleep_input_event(
        &mut active_keyboard_name,
        InputEvent::KeyboardLifecycleChanged {
            active_name: Some("WriterDeck KB".into()),
            lifecycle: KeyboardLifecycle::ReaderAttached,
        },
    ));
    assert_eq!(active_keyboard_name.as_deref(), Some("WriterDeck KB"));

    assert!(!handle_soft_sleep_input_event(
        &mut active_keyboard_name,
        InputEvent::KeyboardLifecycleChanged {
            active_name: Some("WriterDeck KB".into()),
            lifecycle: KeyboardLifecycle::InputObserved,
        },
    ));
    assert_eq!(active_keyboard_name.as_deref(), Some("WriterDeck KB"));

    assert!(!handle_soft_sleep_input_event(
        &mut active_keyboard_name,
        InputEvent::TouchTap { x: 100, y: 200 },
    ));
    assert!(!handle_soft_sleep_input_event(
        &mut active_keyboard_name,
        InputEvent::KeyStroke(HardwareKeyStroke::simple(KeyCode::A)),
    ));
    assert_eq!(active_keyboard_name.as_deref(), Some("WriterDeck KB"));

    assert!(!handle_soft_sleep_input_event(
        &mut active_keyboard_name,
        InputEvent::KeyboardLifecycleChanged {
            active_name: None,
            lifecycle: KeyboardLifecycle::Disconnected,
        },
    ));
    assert_eq!(active_keyboard_name, None);

    assert!(handle_soft_sleep_input_event(
        &mut active_keyboard_name,
        InputEvent::PowerKey,
    ));
    assert_eq!(active_keyboard_name, None);
}

type ReconnectTargetSlot = Arc<Mutex<Option<(String, Option<String>)>>>;

struct StartupTestBackend {
    refresh_calls: Arc<AtomicUsize>,
    reconnect_calls: Arc<AtomicUsize>,
    reconnect_target: ReconnectTargetSlot,
    devices: Vec<BtDeviceRow>,
}

impl BluetoothBackend for StartupTestBackend {
    fn refresh_status(&mut self) -> BtStatusSnapshot {
        self.refresh_calls.fetch_add(1, Ordering::SeqCst);
        BtStatusSnapshot {
            powered: true,
            devices: self.devices.clone(),
            ..BtStatusSnapshot::default()
        }
    }

    fn set_powered(&mut self, _: bool) -> Result<(), crate::kernel::BtErrorKind> {
        Ok(())
    }

    fn set_scanning(&mut self, _: bool) -> Result<(), crate::kernel::BtErrorKind> {
        Ok(())
    }

    fn connect_device(&mut self, mac: &str) -> Result<ConnectOutcome, crate::kernel::BtErrorKind> {
        Ok(ConnectOutcome {
            mac: mac.to_string(),
            name: None,
            paired: true,
        })
    }

    fn auto_reconnect_device(
        &mut self,
        mac: &str,
        fallback_name: Option<&str>,
    ) -> AutoReconnectOutcome {
        self.reconnect_calls.fetch_add(1, Ordering::SeqCst);
        *self.reconnect_target.lock().unwrap() =
            Some((mac.to_string(), fallback_name.map(str::to_string)));
        AutoReconnectOutcome::AlreadyActive
    }

    fn disconnect_device(&mut self, _: &str) -> Result<(), crate::kernel::BtErrorKind> {
        Ok(())
    }
}

#[test]
fn startup_bluetooth_adopts_existing_uhid_keyboard_without_auto_reconnect() {
    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let reconnect_calls = Arc::new(AtomicUsize::new(0));
    let reconnect_target = Arc::new(Mutex::new(None));
    let backend = StartupTestBackend {
        refresh_calls: Arc::clone(&refresh_calls),
        reconnect_calls: Arc::clone(&reconnect_calls),
        reconnect_target,
        devices: vec![
            BtDeviceRow {
                mac: "11:22:33:44:55:66".into(),
                name: "WriterDeck KB".into(),
                paired: true,
                connected: true,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
            BtDeviceRow {
                mac: "22:33:44:55:66:77".into(),
                name: "WriterDeck KB".into(),
                paired: true,
                connected: false,
                is_hid_candidate: true,
                is_keyboard_hint: true,
            },
        ],
    };
    let mut bt = BluetoothService::spawn_with_keyboard_nodes(Box::new(backend), || {
        vec![SysfsKeyboardNode {
            name: "WriterDeck KB".into(),
            uniq: None,
            phys: None,
            sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
        }]
    });
    let config = AppConfig {
        bt_auto_connect: true,
        bt_last_mac: Some("AA:BB:CC:DD:EE:FF".into()),
        bt_last_name: Some("Old KB".into()),
        ..AppConfig::default()
    };

    schedule_startup_bluetooth(&bt, &config, Some(("WriterDeck KB".into(), true)));

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut connected = None;
    while Instant::now() < deadline && connected.is_none() {
        for ev in bt.poll_events() {
            if let BtEvent::DeviceConnected { mac, name, paired } = ev {
                connected = Some((mac, name, paired));
                break;
            }
        }
        thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(
        connected,
        Some((
            "11:22:33:44:55:66".to_string(),
            "WriterDeck KB".to_string(),
            true
        ))
    );
    assert!(refresh_calls.load(Ordering::SeqCst) >= 1);
    assert_eq!(reconnect_calls.load(Ordering::SeqCst), 0);

    bt.shutdown(Duration::from_secs(2));
}

#[test]
fn startup_bluetooth_auto_reconnects_when_no_uhid_keyboard_is_present() {
    let config = AppConfig {
        bt_auto_connect: true,
        bt_last_mac: Some("AA:BB:CC:DD:EE:FF".into()),
        bt_last_name: Some("Remembered KB".into()),
        ..AppConfig::default()
    };

    for existing in [None, Some(("Built-in KB".to_string(), false))] {
        let refresh_calls = Arc::new(AtomicUsize::new(0));
        let reconnect_calls = Arc::new(AtomicUsize::new(0));
        let reconnect_target = Arc::new(Mutex::new(None));
        let backend = StartupTestBackend {
            refresh_calls,
            reconnect_calls: Arc::clone(&reconnect_calls),
            reconnect_target: Arc::clone(&reconnect_target),
            devices: Vec::new(),
        };
        let mut bt = BluetoothService::spawn_with_keyboard_nodes(Box::new(backend), Vec::new);

        schedule_startup_bluetooth(&bt, &config, existing);

        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline && reconnect_calls.load(Ordering::SeqCst) == 0 {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(reconnect_calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            *reconnect_target.lock().unwrap(),
            Some((
                "AA:BB:CC:DD:EE:FF".to_string(),
                Some("Remembered KB".to_string())
            ))
        );
        bt.shutdown(Duration::from_secs(2));
    }
}

#[test]
fn bt_suspend_ack_timeout_matches_power_off_policy() {
    assert_eq!(
        bt_suspend_ack_timeout_for(true),
        BT_SUSPEND_POWER_OFF_ACK_TIMEOUT
    );
    assert_eq!(bt_suspend_ack_timeout_for(false), BT_SUSPEND_ACK_TIMEOUT);
}

// ---------------------------------------------------------------------------
// Host lifecycle tests (sleep abort, wake, low-battery exit 42, coalescing)
// ---------------------------------------------------------------------------

const TEST_TIMINGS: RuntimeTimings = RuntimeTimings {
    battery_poll_interval: Duration::from_millis(1),
    main_loop_active_timeout: Duration::from_millis(10),
    main_loop_idle_timeout: Duration::from_millis(20),
    soft_sleep_retry_secs: &[60],
    soft_sleep_poll_timeout: Duration::from_millis(10),
    soft_sleep_battery_check_interval: Duration::from_millis(1),
    wake_cooldown: Duration::from_millis(50),
    pre_suspend_settle: Duration::ZERO,
    post_wake_settle: Duration::ZERO,
    post_wake_hotplug_wait: Duration::ZERO,
    shutdown_retry_delay: Duration::ZERO,
    shutdown_sync_settle: Duration::ZERO,
};

struct MockDrawCall {
    width: u16,
    height: u16,
    waveform: Waveform,
    is_flashing: bool,
}

struct MockDisplay {
    w: u16,
    h: u16,
    calls: RefCell<Vec<MockDrawCall>>,
    wait_calls: Cell<usize>,
}

impl MockDisplay {
    fn new(w: u16, h: u16) -> Self {
        Self {
            w,
            h,
            calls: RefCell::new(Vec::new()),
            wait_calls: Cell::new(0),
        }
    }
}

impl DisplayBackend for MockDisplay {
    fn width(&self) -> u16 {
        self.w
    }

    fn height(&self) -> u16 {
        self.h
    }

    fn draw_gray(&self, req: DrawGrayRequest<'_>) -> Result<(), DisplayError> {
        self.calls.borrow_mut().push(MockDrawCall {
            width: req.width,
            height: req.height,
            waveform: req.waveform,
            is_flashing: req.is_flashing,
        });
        Ok(())
    }

    fn wait_for_complete(&self) -> Result<(), DisplayError> {
        self.wait_calls.set(self.wait_calls.get() + 1);
        Ok(())
    }
}

struct MockHardware {
    states: VecDeque<DeviceState>,
    current: DeviceState,
    suspend_fl_calls: usize,
    resume_fl_calls: usize,
    restore_initial_calls: usize,
    suspend_ram_calls: usize,
    suspend_ram_result: Result<(), io::ErrorKind>,
}

impl MockHardware {
    fn new(battery_pct: u8, is_charging: bool) -> Self {
        Self {
            states: VecDeque::new(),
            current: DeviceState {
                brightness: 30,
                warmth: 20,
                battery_pct,
                has_brightness: true,
                has_warmth: true,
                is_charging,
            },
            suspend_fl_calls: 0,
            resume_fl_calls: 0,
            restore_initial_calls: 0,
            suspend_ram_calls: 0,
            suspend_ram_result: Ok(()),
        }
    }
}

impl HardwareBackend for MockHardware {
    fn set_frontlight(&mut self, brightness: Option<u8>, warmth: Option<u8>) {
        if let Some(b) = brightness {
            self.current.brightness = b.min(100);
        }
        if let Some(w) = warmth {
            self.current.warmth = w.min(100);
        }
    }

    fn read_state(&mut self) -> DeviceState {
        if let Some(next) = self.states.pop_front() {
            self.current = next;
        }
        self.current
    }

    fn suspend_frontlight(&mut self) {
        self.suspend_fl_calls += 1;
    }

    fn resume_frontlight(&mut self) {
        self.resume_fl_calls += 1;
    }

    fn restore_initial_frontlight(&mut self) {
        self.restore_initial_calls += 1;
    }

    fn suspend_to_ram(&mut self) -> io::Result<()> {
        self.suspend_ram_calls += 1;
        self.suspend_ram_result.map_err(io::Error::from)
    }
}

#[derive(Default)]
struct MockPlatform {
    caps: Option<DeviceCapabilities>,
    sync_calls: usize,
    tz_calls: usize,
    trim_calls: usize,
    existing_kb: Option<(String, bool)>,
}

impl RuntimePlatform for MockPlatform {
    fn capabilities(&self) -> DeviceCapabilities {
        self.caps.unwrap_or(KOBO_CAPABILITIES)
    }

    fn sync_filesystem(&mut self) {
        self.sync_calls += 1;
    }

    fn find_existing_keyboard(&mut self, _width: u16, _height: u16) -> Option<(String, bool)> {
        self.existing_kb.clone()
    }

    fn sync_kernel_timezone(&mut self, _context: &str) {
        self.tz_calls += 1;
    }

    fn trim_managed_log_if_needed(&mut self) {
        self.trim_calls += 1;
    }

    fn bt_suspend_ack_timeout(&self) -> Duration {
        Duration::from_millis(200)
    }
}

fn make_test_app(tag: &str, battery_pct: u8) -> (PathBuf, WriterApp) {
    let root = temp_test_path(tag);
    std::fs::create_dir_all(&root).unwrap();
    let config_path = root.join("momoji.conf");
    let config = AppConfig {
        bt_auto_connect: false,
        ..AppConfig::default()
    };
    let dict = Box::new(EmptyKkcDictionary);
    let user_store = UserDictionaryStore::open(&root.join("dict"));
    let lexicon = load_composite_lexicon(None);
    let ime = build_ime_controller_with_lexicon(dict, user_store, Arc::clone(&lexicon));
    let drafts = DraftRepository::open(root.join("drafts"));
    let fonts = SwashFontEngine::empty();
    let backend = StartupTestBackend {
        refresh_calls: Arc::new(AtomicUsize::new(0)),
        reconnect_calls: Arc::new(AtomicUsize::new(0)),
        reconnect_target: Arc::new(Mutex::new(None)),
        devices: Vec::new(),
    };
    let bt = BluetoothService::spawn_with_keyboard_nodes(Box::new(backend), Vec::new);
    let device_state = DeviceState {
        brightness: 30,
        warmth: 20,
        battery_pct,
        has_brightness: true,
        has_warmth: true,
        is_charging: false,
    };
    let app = WriterApp::new(WriterAppDeps {
        config,
        config_path,
        ime: Box::new(ime),
        lexicon,
        drafts,
        fonts,
        bt,
        device_state,
        native_w: 240,
        native_h: 320,
    });
    (root, app)
}

#[test]
fn sleep_cycle_aborts_suspend_when_manuscript_flush_fails() {
    let (root, mut app) = make_test_app("momoji-rt-sleep-abort", 80);
    // Insert text so the draft is dirty and must be flushed before suspend.
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    // Place a directory at `<draft_id>.tmp` so atomic staging `File::create` fails reliably
    // even when tests run as root (unlike chmod).
    let draft_id = app.current_draft_id();
    let blocking_tmp = root.join("drafts").join(format!("{draft_id}.tmp"));
    std::fs::create_dir_all(&blocking_tmp).unwrap();

    let fb = MockDisplay::new(240, 320);
    let mut hw = MockHardware::new(80, false);
    let mut platform = MockPlatform::default();
    let (_tx, rx) = mpsc::channel();
    let running = AtomicBool::new(true);

    run_sleep_cycle_with(
        &mut app,
        &fb,
        &mut hw,
        &rx,
        &running,
        &mut platform,
        TEST_TIMINGS,
    );

    assert_eq!(hw.suspend_fl_calls, 0, "frontlight must stay on on abort");
    assert_eq!(hw.suspend_ram_calls, 0, "suspend must abort on flush fail");
    assert_eq!(platform.trim_calls, 1);
    assert_eq!(platform.sync_calls, 0);
    assert!(
        !fb.calls.borrow().is_empty(),
        "notice frame must be flushed"
    );

    app.bt_mut().shutdown(Duration::from_millis(200));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn sleep_cycle_suspends_and_resumes_cleanly_on_normal_wake() {
    let (root, mut app) = make_test_app("momoji-rt-sleep-ok", 80);
    let fb = MockDisplay::new(240, 320);
    let mut hw = MockHardware::new(80, false);
    let mut platform = MockPlatform::default();
    let (_tx, rx) = mpsc::channel();
    let running = AtomicBool::new(true);

    run_sleep_cycle_with(
        &mut app,
        &fb,
        &mut hw,
        &rx,
        &running,
        &mut platform,
        TEST_TIMINGS,
    );

    assert_eq!(hw.suspend_fl_calls, 1);
    assert_eq!(hw.suspend_ram_calls, 1);
    assert_eq!(hw.resume_fl_calls, 1);
    assert_eq!(platform.sync_calls, 1);
    assert_eq!(platform.tz_calls, 1);
    assert!(!app.exit_requested());
    assert!(fb.wait_calls.get() >= 1);
    assert!(fb.calls.borrow().iter().any(|c| c.width == 240
        && c.height == 320
        && c.waveform == Waveform::Gc16
        && c.is_flashing));

    app.bt_mut().shutdown(Duration::from_millis(200));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn sleep_cycle_requests_low_battery_exit_on_wake_without_resuming_frontlight() {
    let (root, mut app) = make_test_app("momoji-rt-sleep-lowbat", 80);
    let fb = MockDisplay::new(240, 320);
    let mut hw = MockHardware::new(15, false);
    let mut platform = MockPlatform::default();
    let (_tx, rx) = mpsc::channel();
    let running = AtomicBool::new(true);

    run_sleep_cycle_with(
        &mut app,
        &fb,
        &mut hw,
        &rx,
        &running,
        &mut platform,
        TEST_TIMINGS,
    );

    assert_eq!(hw.suspend_fl_calls, 1);
    assert_eq!(hw.suspend_ram_calls, 1);
    assert_eq!(
        hw.resume_fl_calls, 0,
        "must not relight on low-battery exit"
    );
    assert_eq!(app.exit_reason(), Some(ExitReason::LowBattery));

    let code = run_shutdown_with(app, &fb, &mut hw, &running, &mut platform, TEST_TIMINGS);
    assert_eq!(code, 42);
    assert_eq!(hw.restore_initial_calls, 1);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn soft_sleep_holds_until_power_key_or_low_battery() {
    let (root, mut app) = make_test_app("momoji-rt-soft-sleep-wake", 80);
    let fb = MockDisplay::new(240, 320);
    let mut hw = MockHardware::new(80, false);
    hw.suspend_ram_result = Err(io::ErrorKind::WouldBlock);
    let mut platform = MockPlatform::default();
    let (tx, rx) = mpsc::channel();
    tx.send(InputEvent::PowerKey).unwrap();
    let running = AtomicBool::new(true);

    run_sleep_cycle_with(
        &mut app,
        &fb,
        &mut hw,
        &rx,
        &running,
        &mut platform,
        TEST_TIMINGS,
    );
    assert_eq!(hw.suspend_ram_calls, 1);
    assert_eq!(hw.resume_fl_calls, 1);
    assert!(!app.exit_requested());
    app.bt_mut().shutdown(Duration::from_millis(200));
    let _ = std::fs::remove_dir_all(root);

    let (root2, mut app2) = make_test_app("momoji-rt-soft-sleep-lowbat", 80);
    let fb2 = MockDisplay::new(240, 320);
    let mut hw2 = MockHardware::new(10, false);
    hw2.suspend_ram_result = Err(io::ErrorKind::WouldBlock);
    let mut platform2 = MockPlatform::default();
    let (_tx2, rx2) = mpsc::channel();
    let running2 = AtomicBool::new(true);

    run_sleep_cycle_with(
        &mut app2,
        &fb2,
        &mut hw2,
        &rx2,
        &running2,
        &mut platform2,
        TEST_TIMINGS,
    );
    assert_eq!(app2.exit_reason(), Some(ExitReason::LowBattery));
    app2.bt_mut().shutdown(Duration::from_millis(200));
    let _ = std::fs::remove_dir_all(root2);
}

#[test]
fn event_loop_coalesces_batch_and_low_battery_shutdown_returns_42() {
    let (root, mut app) = make_test_app("momoji-rt-loop-lowbat", 80);
    let fb = MockDisplay::new(240, 320);
    let mut hw = MockHardware::new(80, false);
    hw.states.push_back(DeviceState {
        brightness: 30,
        warmth: 20,
        battery_pct: 12,
        has_brightness: true,
        has_warmth: true,
        is_charging: false,
    });
    let mut platform = MockPlatform::default();
    let (tx, rx) = mpsc::channel();
    tx.send(InputEvent::KeyStroke(HardwareKeyStroke::simple(KeyCode::A)))
        .unwrap();
    tx.send(InputEvent::KeyStroke(HardwareKeyStroke::simple(KeyCode::B)))
        .unwrap();
    let running = AtomicBool::new(true);

    thread::sleep(Duration::from_millis(5));
    run_event_loop_with(
        &mut app,
        &fb,
        &mut hw,
        &rx,
        &running,
        &mut platform,
        EventLoopConfig {
            timings: TEST_TIMINGS,
            perf_enabled: false,
        },
    );

    assert_eq!(app.exit_reason(), Some(ExitReason::LowBattery));
    let code = run_shutdown_with(app, &fb, &mut hw, &running, &mut platform, TEST_TIMINGS);
    assert_eq!(code, 42);
    assert_eq!(platform.sync_calls, 1);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn normal_shutdown_returns_exit_code_0_and_restores_frontlight() {
    let (root, app) = make_test_app("momoji-rt-shutdown-0", 80);
    let fb = MockDisplay::new(240, 320);
    let mut hw = MockHardware::new(80, false);
    let mut platform = MockPlatform::default();
    let running = AtomicBool::new(true);

    let code = run_shutdown_with(app, &fb, &mut hw, &running, &mut platform, TEST_TIMINGS);
    assert_eq!(code, 0);
    assert!(!running.load(Ordering::SeqCst));
    assert_eq!(hw.restore_initial_calls, 1);
    assert_eq!(platform.sync_calls, 1);
    assert!(fb
        .calls
        .borrow()
        .iter()
        .any(|c| c.waveform == Waveform::Gc16 && c.is_flashing));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn sleep_and_shutdown_teardown_furigana_edit_and_menu_without_leaking_ruby_ime() {
    use crate::ime::ImePhase;

    // 1. Sleep during FuriganaEdit + active ruby IME PreEdit + OverlayMenu.
    let (root, mut app) = make_test_app("momoji-rt-sleep-ruby-teardown", 80);
    let saved_prefs = app.config().ime;
    app.doc_buffer_mut().set_text("本文", None, true);
    app.sync_last_saved_state();
    app.set_active_doc_dirty(false);

    app.open_furigana_edit(0..6, "本文", "").unwrap();
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::K));
    app.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::A));
    assert_eq!(app.ime().phase(), ImePhase::PreEdit);
    assert!(!app.ime().learning_enabled());

    let fb = MockDisplay::new(240, 320);
    let mut hw = MockHardware::new(80, false);
    let mut platform = MockPlatform::default();
    let (_tx, rx) = mpsc::channel();
    let running = AtomicBool::new(true);

    run_sleep_cycle_with(
        &mut app,
        &fb,
        &mut hw,
        &rx,
        &running,
        &mut platform,
        TEST_TIMINGS,
    );

    assert!(app.editor_overlay().is_none());
    assert!(!app.menu_open());
    assert_eq!(app.ime().phase(), ImePhase::Idle);
    assert!(app.ime().learning_enabled());
    assert_eq!(app.config().ime, saved_prefs);
    assert_eq!(app.doc_buffer().text(), "本文");
    assert!(!app.doc_dirty());

    // Open OverlayMenu and verify sleep closes it too.
    app.set_menu_open(true);
    assert!(app.menu_open());
    run_sleep_cycle_with(
        &mut app,
        &fb,
        &mut hw,
        &rx,
        &running,
        &mut platform,
        TEST_TIMINGS,
    );
    assert!(!app.menu_open());

    app.bt_mut().shutdown(Duration::from_millis(200));
    let _ = std::fs::remove_dir_all(root);

    // 2. Shutdown during FuriganaEdit + active ruby IME PreEdit.
    let (root2, mut app2) = make_test_app("momoji-rt-shutdown-ruby-teardown", 80);
    app2.doc_buffer_mut().set_text("原稿", None, true);
    app2.sync_last_saved_state();
    app2.set_active_doc_dirty(false);
    app2.open_furigana_edit(0..6, "原稿", "").unwrap();
    app2.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::N));
    app2.handle_key_stroke(HardwareKeyStroke::simple(KeyCode::I));
    assert_eq!(app2.ime().phase(), ImePhase::PreEdit);

    let fb2 = MockDisplay::new(240, 320);
    let mut hw2 = MockHardware::new(80, false);
    let mut platform2 = MockPlatform::default();
    let running2 = AtomicBool::new(true);

    let code = run_shutdown_with(
        app2,
        &fb2,
        &mut hw2,
        &running2,
        &mut platform2,
        TEST_TIMINGS,
    );
    assert_eq!(code, 0);
    let saved_files: Vec<_> = std::fs::read_dir(root2.join("drafts"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "txt"))
        .collect();
    for entry in saved_files {
        let content = std::fs::read_to_string(entry.path()).unwrap();
        assert!(!content.contains("に"), "ruby pre-edit leaked: {content}");
    }
    let _ = std::fs::remove_dir_all(root2);
}

#[test]
fn low_battery_threshold_from_capabilities_governs_event_loop_and_sleep() {
    // 1. Higher threshold (25%) triggers LowBattery exit at 20% in event loop.
    let (root1, mut app1) = make_test_app("momoji-rt-cap-bat-high", 20);
    let fb1 = MockDisplay::new(240, 320);
    let mut hw1 = MockHardware::new(20, false);
    let mut platform1 = MockPlatform {
        caps: Some(DeviceCapabilities {
            low_battery_exit_pct: 25,
            ..KOBO_CAPABILITIES
        }),
        ..MockPlatform::default()
    };
    let (_tx1, rx1) = mpsc::channel();
    let running1 = AtomicBool::new(true);
    let fast_timings = RuntimeTimings {
        battery_poll_interval: Duration::ZERO,
        main_loop_active_timeout: Duration::from_millis(5),
        main_loop_idle_timeout: Duration::from_millis(5),
        ..TEST_TIMINGS
    };
    run_event_loop_with(
        &mut app1,
        &fb1,
        &mut hw1,
        &rx1,
        &running1,
        &mut platform1,
        EventLoopConfig {
            timings: fast_timings,
            perf_enabled: false,
        },
    );
    assert_eq!(app1.exit_reason(), Some(ExitReason::LowBattery));
    app1.bt_mut().shutdown(Duration::from_millis(200));
    let _ = std::fs::remove_dir_all(root1);

    // 2. Lower threshold (10%) does NOT trigger LowBattery exit at 15% on sleep wake.
    let (root2, mut app2) = make_test_app("momoji-rt-cap-bat-low", 15);
    let fb2 = MockDisplay::new(240, 320);
    let mut hw2 = MockHardware::new(15, false);
    let mut platform2 = MockPlatform {
        caps: Some(DeviceCapabilities {
            low_battery_exit_pct: 10,
            ..KOBO_CAPABILITIES
        }),
        ..MockPlatform::default()
    };
    let (_tx2, rx2) = mpsc::channel();
    let running2 = AtomicBool::new(true);
    run_sleep_cycle_with(
        &mut app2,
        &fb2,
        &mut hw2,
        &rx2,
        &running2,
        &mut platform2,
        TEST_TIMINGS,
    );
    assert_eq!(app2.exit_reason(), None);
    assert_eq!(hw2.resume_fl_calls, 1);
    app2.bt_mut().shutdown(Duration::from_millis(200));
    let _ = std::fs::remove_dir_all(root2);
}

#[test]
fn startup_bluetooth_skipped_when_capability_disabled() {
    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let reconnect_calls = Arc::new(AtomicUsize::new(0));
    let backend = StartupTestBackend {
        refresh_calls: Arc::clone(&refresh_calls),
        reconnect_calls: Arc::clone(&reconnect_calls),
        reconnect_target: Arc::new(Mutex::new(None)),
        devices: Vec::new(),
    };
    let mut bt = BluetoothService::spawn_with_keyboard_nodes(Box::new(backend), Vec::new);
    let config = AppConfig {
        bt_auto_connect: true,
        bt_last_mac: Some("AA:BB:CC:DD:EE:FF".into()),
        bt_last_name: Some("Remembered KB".into()),
        ..AppConfig::default()
    };

    super::schedule_startup_bluetooth_if_enabled(
        &bt,
        &config,
        Some(("WriterDeck KB".into(), true)),
        false,
    );
    thread::sleep(Duration::from_millis(100));
    assert_eq!(refresh_calls.load(Ordering::SeqCst), 0);
    assert_eq!(reconnect_calls.load(Ordering::SeqCst), 0);
    bt.shutdown(Duration::from_secs(2));
}
