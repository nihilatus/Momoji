use super::*;

fn temp_log_path() -> PathBuf {
    env::temp_dir().join(format!(
        "momoji-log-trim-{}-{}",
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
fn asset_preflight_rejects_missing_assets_without_touching_user_data() {
    let root = env::temp_dir().join(format!(
        "momoji-asset-preflight-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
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
    let path = temp_log_path();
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
    let path = temp_log_path();
    let mut contents = vec![0xFFu8, 0xFE];
    contents.extend_from_slice(b"broken\nline2\nline3\nline4\n");
    std::fs::write(&path, &contents).unwrap();
    trim_tmp_log_if_needed(&path, 1, 2).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"line3\nline4\n");

    // No trailing newline: the partial last line still counts.
    let mut contents = vec![0xFFu8];
    contents.extend_from_slice(b"broken\nline2\npartial-tail");
    std::fs::write(&path, &contents).unwrap();
    trim_tmp_log_if_needed(&path, 1, 2).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"line2\npartial-tail");
    let _ = std::fs::remove_file(path);
}

#[test]
fn soft_sleep_tracks_keyboard_lifecycle_and_wakes_only_on_power_key() {
    use momoji::input::KeyboardLifecycle;
    use momoji::kernel::{HardwareKeyStroke, KeyCode};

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

type ReconnectTargetSlot = Arc<std::sync::Mutex<Option<(String, Option<String>)>>>;

struct StartupTestBackend {
    refresh_calls: Arc<std::sync::atomic::AtomicUsize>,
    reconnect_calls: Arc<std::sync::atomic::AtomicUsize>,
    reconnect_target: ReconnectTargetSlot,
    devices: Vec<momoji::bluetooth::BtDeviceRow>,
}

impl momoji::bluetooth::BluetoothBackend for StartupTestBackend {
    fn refresh_status(&mut self) -> momoji::bluetooth::BtStatusSnapshot {
        self.refresh_calls.fetch_add(1, Ordering::SeqCst);
        momoji::bluetooth::BtStatusSnapshot {
            powered: true,
            devices: self.devices.clone(),
            ..momoji::bluetooth::BtStatusSnapshot::default()
        }
    }

    fn set_powered(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }

    fn set_scanning(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }

    fn connect_device(&mut self, mac: &str) -> Result<momoji::bluetooth::ConnectOutcome, String> {
        Ok(momoji::bluetooth::ConnectOutcome {
            mac: mac.to_string(),
            name: None,
            paired: true,
        })
    }

    fn auto_reconnect_device(
        &mut self,
        mac: &str,
        fallback_name: Option<&str>,
    ) -> momoji::bluetooth::AutoReconnectOutcome {
        self.reconnect_calls.fetch_add(1, Ordering::SeqCst);
        *self.reconnect_target.lock().unwrap() =
            Some((mac.to_string(), fallback_name.map(str::to_string)));
        momoji::bluetooth::AutoReconnectOutcome::AlreadyActive
    }

    fn disconnect_device(&mut self, _: &str) -> Result<(), String> {
        Ok(())
    }
}

#[test]
fn startup_bluetooth_adopts_existing_uhid_keyboard_without_auto_reconnect() {
    use momoji::bluetooth::BtDeviceRow;
    use momoji::bluetooth::BtEvent;
    use momoji::kernel::SysfsKeyboardNode;
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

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
    use std::sync::atomic::AtomicUsize;
    use std::sync::Mutex;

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
