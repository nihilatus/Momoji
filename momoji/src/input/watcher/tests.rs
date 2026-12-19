use super::*;
use momoji_test_support::{
    input_watcher_registry_sequence, input_watcher_sysfs_snapshots, WatcherRegistryOp,
};

fn parse_lifecycle_label(label: &str) -> KeyboardLifecycle {
    match label {
        "ReaderAttached" => KeyboardLifecycle::ReaderAttached,
        "InputObserved" => KeyboardLifecycle::InputObserved,
        "Disconnected" => KeyboardLifecycle::Disconnected,
        other => panic!("unexpected lifecycle fixture label {other:?}"),
    }
}

#[test]
fn active_keyboard_registry_handles_same_path_replacement_without_race() {
    let mut reg = ActiveKeyboardRegistry::default();
    let mut handles: HashMap<String, (u64, Arc<AtomicBool>)> = HashMap::new();

    for step in input_watcher_registry_sequence("same_path_replacement") {
        let path = PathBuf::from(&step.path);
        match step.op {
            WatcherRegistryOp::Attach => {
                let attached = reg.prepare_attach(&path, &step.sysfs_target);
                assert_eq!(Some(attached), step.expect_attach);
                if let Some(ref cancelled_handle) = step.expect_cancelled {
                    assert!(handles[cancelled_handle].1.load(Ordering::Relaxed));
                } else {
                    for (_, cancel) in handles.values() {
                        assert!(!cancel.load(Ordering::Relaxed));
                    }
                }
                if attached {
                    let cancel = Arc::new(AtomicBool::new(false));
                    let (gen_id, primary) =
                        reg.register(path, step.name, step.sysfs_target, Arc::clone(&cancel));
                    assert_eq!(Some(gen_id), step.expect_gen);
                    assert_eq!(primary, step.expect_primary);
                    let handle_name = step.handle.expect("attach step requires handle");
                    handles.insert(handle_name, (gen_id, cancel));
                } else {
                    assert_eq!(reg.primary_name(), step.expect_primary);
                }
            }
            WatcherRegistryOp::Detach => {
                let handle_name = step.handle.expect("detach step requires handle");
                let (gen_id, _) = handles[&handle_name];
                let removed = reg.unregister_if_gen(&path, gen_id);
                if step.expect_removed == Some(true) {
                    assert_eq!(removed, Some(step.expect_primary.clone()));
                } else {
                    assert_eq!(removed, None);
                }
                assert_eq!(reg.primary_name(), step.expect_primary);
            }
        }
    }
}

#[test]
fn keyboard_hotplug_registry_emits_single_lifecycle_event_per_transition() {
    let mut reg = ActiveKeyboardRegistry::default();
    let (tx, rx) = mpsc::channel::<InputEvent>();
    let drain_events = |rx: &mpsc::Receiver<InputEvent>| -> Vec<InputEvent> {
        let mut events = Vec::new();
        while let Ok(ev) = rx.try_recv() {
            events.push(ev);
        }
        events
    };

    let mut handles: HashMap<String, (u64, Arc<AtomicBool>)> = HashMap::new();
    for step in input_watcher_registry_sequence("lifecycle_transitions") {
        let path = PathBuf::from(&step.path);
        match step.op {
            WatcherRegistryOp::Attach => {
                let attached = reg.prepare_attach(&path, &step.sysfs_target);
                assert_eq!(Some(attached), step.expect_attach);
                if let Some(ref cancelled_handle) = step.expect_cancelled {
                    assert!(handles[cancelled_handle].1.load(Ordering::Relaxed));
                }
                let cancel = Arc::new(AtomicBool::new(false));
                let gen_id = reg.register_and_notify(
                    path,
                    step.name,
                    step.sysfs_target,
                    Arc::clone(&cancel),
                    &tx,
                );
                assert_eq!(Some(gen_id), step.expect_gen);
                let handle_name = step.handle.expect("attach step requires handle");
                handles.insert(handle_name, (gen_id, cancel));
            }
            WatcherRegistryOp::Detach => {
                let handle_name = step.handle.expect("detach step requires handle");
                let (gen_id, _) = handles[&handle_name];
                reg.unregister_if_gen_and_notify(&path, gen_id, &tx);
            }
        }

        let expected = match step.expect_lifecycle.as_deref() {
            Some(label) => vec![InputEvent::KeyboardLifecycleChanged {
                active_name: step.expect_primary,
                lifecycle: parse_lifecycle_label(label),
            }],
            None => Vec::new(),
        };
        assert_eq!(drain_events(&rx), expected);
    }
}

#[test]
fn diff_sysfs_snapshot_detects_appear_vanish_target_change_and_steady_state() {
    let mut logged = HashMap::new();

    for step in input_watcher_sysfs_snapshots() {
        let mut appeared = Vec::new();
        let changed = diff_sysfs_snapshot(&mut logged, &step.entries, |idx, target| {
            appeared.push((idx, target.to_string()));
        });
        assert_eq!(
            changed, step.expect_changed,
            "step {} changed mismatch",
            step.step
        );
        assert_eq!(
            appeared, step.expect_appeared,
            "step {} appeared mismatch",
            step.step
        );
        for absent_idx in step.expect_absent {
            assert!(
                !logged.contains_key(&absent_idx),
                "step {} expected event{} to be absent",
                step.step,
                absent_idx
            );
        }
    }
}

#[test]
fn hotplug_scan_policy_rescans_only_on_startup_topology_retry_reader_exit_or_fallback() {
    let mut policy = HotplugScanPolicy::new(Duration::from_secs(10));
    let t0 = Instant::now();

    // 1. Initial startup scan always triggers even without topology delta
    assert!(policy.should_scan(false, false, t0));
    policy.record_scan(t0, false);

    // Idle ticks before fallback interval do not trigger scan
    assert!(!policy.should_scan(false, false, t0 + Duration::from_millis(400)));
    assert!(!policy.should_scan(false, false, t0 + Duration::from_secs(9)));

    // 2. Topology change immediately triggers rescan
    let t1 = t0 + Duration::from_millis(800);
    assert!(policy.should_scan(true, false, t1));
    // Simulate File::open failure requiring retry on next tick
    policy.record_scan(t1, true);

    // 3a. Pending open retry triggers rescan even without topology change
    let t2 = t1 + Duration::from_millis(400);
    assert!(policy.should_scan(false, false, t2));
    policy.record_scan(t2, false);
    assert!(!policy.should_scan(false, false, t2 + Duration::from_millis(400)));

    // 3b. Abnormal reader thread exit flag triggers rescan even without topology change
    let t3 = t2 + Duration::from_millis(800);
    assert!(policy.should_scan(false, true, t3));
    policy.record_scan(t3, false);

    // 4. 10-second fallback patrol triggers rescan after interval elapses
    assert!(!policy.should_scan(false, false, t3 + Duration::from_millis(9999)));
    assert!(policy.should_scan(false, false, t3 + Duration::from_secs(10)));
}

#[test]
fn unmapped_keycode_reporter_dedups_per_session_until_new_code_or_debug() {
    let mut resident = UnmappedKeycodeReporter::new(false);
    assert!(resident.should_report(999));
    assert!(!resident.should_report(999), "same code reports once");
    assert!(resident.should_report(1000), "a new code reports again");
    assert!(!resident.should_report(1000));

    let mut debug = UnmappedKeycodeReporter::new(true);
    assert!(debug.should_report(999));
    assert!(debug.should_report(999), "debug mode reports every press");

    // Modifiers are never unmapped-key candidates.
    for code in [29, 42, 54, 56, 58, 97, 100] {
        assert!(is_modifier_keycode(code), "code={code}");
        assert_eq!(linux_keycode_to_ime(code), None, "code={code}");
    }
    assert!(!is_modifier_keycode(999));
}

#[test]
fn unmapped_keycode_reporter_caps_resident_reports() {
    let mut resident = UnmappedKeycodeReporter::new(false);
    for code in 0..64u16 {
        assert!(resident.should_report(500 + code), "code={}", 500 + code);
    }
    assert!(
        !resident.should_report(9999),
        "beyond the cap, new codes stay silent instead of flooding the log"
    );
    assert!(
        !resident.should_report(500),
        "already-reported codes stay silent"
    );
}
