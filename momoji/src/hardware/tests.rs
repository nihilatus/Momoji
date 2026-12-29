use super::*;
use momoji_test_support::{lm3630a_native_matrix, lm3630a_retained_channel, TestSandbox};

fn write_attribute(root: &Path, relative_path: &str, value: &str) -> PathBuf {
    let path = root.join(relative_path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, value).unwrap();
    path
}

fn mock_lm3630a(root: &Path, led: i32, leda: i32, ledb: i32) -> FrontlightBackend {
    let paths = [
        ("lm3630a_led", led, 100),
        ("lm3630a_leda", leda, 255),
        ("lm3630a_ledb", ledb, 255),
    ];
    let mut brightness_paths = Vec::new();
    let mut maxima = Vec::new();
    for (name, value, max) in paths {
        brightness_paths.push(write_attribute(
            root,
            &format!("class/backlight/{name}/brightness"),
            &format!("{value}\n"),
        ));
        write_attribute(
            root,
            &format!("class/backlight/{name}/max_brightness"),
            &format!("{max}\n"),
        );
        maxima.push(max);
    }
    FrontlightBackend::Lm3630aDualChannel {
        led_path: brightness_paths[0].clone(),
        leda_path: brightness_paths[1].clone(),
        ledb_path: brightness_paths[2].clone(),
        max_led: maxima[0],
        max_leda: maxima[1],
        max_ledb: maxima[2],
    }
}

fn lm_hardware(root: &Path, led: i32, leda: i32, ledb: i32) -> KoboHardware {
    KoboHardware::from_backend(mock_lm3630a(root, led, leda, ledb), None, None)
}

#[test]
fn brightness_axis_scaling() {
    let axis = SysfsAxis {
        path: PathBuf::from("/mock/brightness"),
        min_val: 0,
        max_val: 100,
        inverted: false,
    };
    assert_eq!(axis.pct_to_raw(0), 0);
    assert_eq!(axis.pct_to_raw(45), 45);
    assert_eq!(axis.pct_to_raw(100), 100);
    assert_eq!(axis.raw_to_pct(45), 45);

    let pwm_axis = SysfsAxis {
        path: PathBuf::from("/mock/pwm"),
        min_val: 0,
        max_val: 255,
        inverted: false,
    };
    assert_eq!(pwm_axis.pct_to_raw(0), 0);
    assert_eq!(pwm_axis.pct_to_raw(50), 128);
    assert_eq!(pwm_axis.pct_to_raw(100), 255);
    assert_eq!(pwm_axis.raw_to_pct(128), 50);
}

#[test]
fn inverted_warmth_axis_scaling() {
    let axis = SysfsAxis {
        path: PathBuf::from("/mock/color"),
        min_val: 0,
        max_val: 10,
        inverted: true,
    };
    assert_eq!(axis.pct_to_raw(0), 10);
    assert_eq!(axis.pct_to_raw(50), 5);
    assert_eq!(axis.pct_to_raw(100), 0);
    assert_eq!(axis.raw_to_pct(10), 0);
    assert_eq!(axis.raw_to_pct(5), 50);
    assert_eq!(axis.raw_to_pct(0), 100);
}

#[test]
fn lm3630a_all_brightness_and_warmth_combinations_stay_within_current_budget() {
    for brightness in 0..=100 {
        for warmth in 0..=100 {
            let (leda, ledb) = lm3630a_mix(brightness, warmth, 255, 255);
            assert!(
                (0..=251).contains(&leda),
                "a={leda}, b={brightness}, w={warmth}"
            );
            assert!(
                (0..=254).contains(&ledb),
                "b={ledb}, b={brightness}, w={warmth}"
            );
            assert!(
                relative_total_current(leda, ledb) <= 1.08,
                "current={}, brightness={brightness}, warmth={warmth}, channels=({leda},{ledb})",
                relative_total_current(leda, ledb)
            );
            if brightness == 0 {
                assert_eq!((brightness as i32, leda, ledb), (0, 0, 0));
            }
        }
    }
}

#[test]
fn lm3630a_native_anchors_log_interpolation_and_half_warmth_match_reference() {
    let matrix = lm3630a_native_matrix();
    let find_entry = |brightness: u8, warmth_step: u8| {
        matrix
            .iter()
            .find(|row| row.brightness_pct == brightness && row.warmth_step == warmth_step)
            .unwrap_or_else(|| {
                panic!("missing LM3630A matrix row ({brightness}%, step {warmth_step})")
            })
    };

    for (brightness, check_half_warmth) in [
        (1, false),
        (10, true),
        (30, true),
        (50, true),
        (70, true),
        (100, true),
    ] {
        let white = find_entry(brightness, 0);
        let warm = find_entry(brightness, 10);
        assert_eq!(lm3630a_mix(brightness, 0, 255, 255).0, white.leda);
        assert_eq!(lm3630a_mix(brightness, 100, 255, 255).1, warm.ledb);
        if check_half_warmth {
            let half = find_entry(brightness, 5);
            let (a, b) = lm3630a_mix(brightness, 50, 255, 255);
            assert!(
                (a - half.leda).abs() <= 6,
                "{brightness}%: {a} vs {}",
                half.leda
            );
            assert!(
                (b - half.ledb).abs() <= 6,
                "{brightness}%: {b} vs {}",
                half.ledb
            );
        }
    }
    let eleven_white = find_entry(11, 0);
    assert_eq!(lm3630a_mix(11, 0, 255, 255).0, eleven_white.leda);
}

#[test]
fn lm3630a_write_order_avoids_white_flash_and_clears_channels_before_gate() {
    let led = Path::new("led");
    let leda = Path::new("leda");
    let ledb = Path::new("ledb");
    let mut writes = Vec::new();
    let record = |path: &Path, value: i32, writes: &mut Vec<(String, i32)>| {
        writes.push((path.to_string_lossy().into_owned(), value));
        Ok(())
    };
    let paths = Lm3630aChannelPaths { led, leda, ledb };
    assert!(write_lm3630a_ordered(
        Lm3630aChannelPaths { ..paths },
        Lm3630aWriteSpec {
            current_led: 20,
            target_led: 40,
            target_leda: 100,
            target_ledb: 110,
            force_led: false,
        },
        |path, value| record(path, value, &mut writes),
    ));
    assert_eq!(
        writes,
        [
            ("led".into(), 40),
            ("leda".into(), 100),
            ("ledb".into(), 110)
        ]
    );

    writes.clear();
    assert!(write_lm3630a_ordered(
        Lm3630aChannelPaths { ..paths },
        Lm3630aWriteSpec {
            current_led: 40,
            target_led: 40,
            target_leda: 120,
            target_ledb: 130,
            force_led: false,
        },
        |path, value| record(path, value, &mut writes),
    ));
    assert_eq!(writes, [("leda".into(), 120), ("ledb".into(), 130)]);

    writes.clear();
    assert!(write_lm3630a_ordered(
        paths,
        Lm3630aWriteSpec {
            current_led: 40,
            target_led: 0,
            target_leda: 0,
            target_ledb: 0,
            force_led: true,
        },
        |path, value| record(path, value, &mut writes),
    ));
    assert_eq!(
        writes,
        [("leda".into(), 0), ("ledb".into(), 0), ("led".into(), 0)]
    );
}

#[test]
fn changing_warmth_while_off_does_not_light_until_brightness_is_set() {
    let sandbox = TestSandbox::new("hw_warmth_off");
    let mut hw = lm_hardware(sandbox.root(), 0, 0, 0);

    hw.set_frontlight(None, Some(60));
    assert_eq!(hw.read_lm3630a_raw(), Some((0, 0, 0)));
    assert_eq!(
        (hw.read_state().brightness, hw.read_state().warmth),
        (0, 60)
    );

    hw.set_frontlight(Some(50), None);
    assert_eq!(hw.read_state().brightness, 50);
    assert_eq!(hw.read_state().warmth, 60);
    assert!(hw.read_lm3630a_raw().unwrap().0 > 0);
}

#[test]
fn retained_channels_are_inferred_but_never_restored_when_starting_off() {
    let sandbox = TestSandbox::new("hw_retained");
    let sample = lm3630a_retained_channel("off_retained_mixed");
    let mut hw = lm_hardware(sandbox.root(), sample.led, sample.leda, sample.ledb);
    assert_eq!((hw.cached_brightness, hw.cached_warmth), (0, 32));

    hw.set_frontlight(None, Some(60));
    assert_eq!(
        hw.read_lm3630a_raw(),
        Some((sample.led, sample.leda, sample.ledb))
    );
    assert_eq!(hw.read_state().warmth, 60);

    hw.set_frontlight(Some(50), Some(60));
    hw.restore_initial_frontlight();
    assert_eq!(hw.read_lm3630a_raw(), Some((0, 0, 0)));
}

#[test]
fn suspend_resume_restores_all_channels_and_cached_values_do_not_drift() {
    let sandbox = TestSandbox::new("hw_suspend_resume");
    let mut hw = lm_hardware(sandbox.root(), 0, 0, 0);
    hw.set_frontlight(Some(43), Some(67));
    let before = hw.read_state();
    for _ in 0..5 {
        assert_eq!(hw.read_state().brightness, before.brightness);
        assert_eq!(hw.read_state().warmth, before.warmth);
    }
    hw.suspend_frontlight();
    let snapshot = hw.suspended_snapshot.expect("saved suspend snapshot");
    assert_eq!(hw.read_lm3630a_raw(), Some((0, 0, 0)));
    hw.resume_frontlight();
    assert!(hw.suspended_snapshot.is_none());
    assert_eq!(
        hw.read_lm3630a_raw(),
        Some((
            snapshot.led_raw.unwrap(),
            snapshot.leda_raw.unwrap(),
            snapshot.ledb_raw.unwrap(),
        ))
    );
    assert_eq!(hw.read_state().brightness, 43);
    assert_eq!(hw.read_state().warmth, 67);
    for _ in 0..5 {
        assert_eq!(hw.read_state().brightness, 43);
        assert_eq!(hw.read_state().warmth, 67);
    }
}

#[test]
fn lm3630a_auto_detection_requires_all_three_readable_valid_nodes() {
    let sandbox = TestSandbox::new("hw_auto_detect");
    let root = sandbox.root();
    mock_lm3630a(root, 0, 0, 0);
    let backend = detect_lm3630a_backend_at(root).unwrap();
    let mut hw = KoboHardware::from_backend(backend, None, None);
    let state = hw.read_state();
    assert!(state.has_brightness);
    assert!(state.has_warmth);
    fs::remove_file(root.join("class/backlight/lm3630a_ledb/max_brightness")).unwrap();
    assert!(detect_lm3630a_backend_at(root).is_none());
}

#[test]
fn brightness_prefers_clara_bw_master_and_never_uses_inactive_or_channel_nodes() {
    let sandbox = TestSandbox::new("hw_prefer_master");
    let root = sandbox.root();
    write_attribute(root, "class/backlight/mxc_msp430.0/brightness", "47\n");
    write_attribute(root, "class/backlight/mxc_msp430.0/max_brightness", "100\n");
    write_attribute(root, "class/backlight/lm3630a_led/brightness", "0\n");
    write_attribute(root, "class/backlight/lm3630a_led/max_brightness", "100\n");
    write_attribute(root, "class/leds/aw99703-bl_FL1/brightness", "20\n");
    write_attribute(root, "class/backlight/lm3630a_leda/brightness", "80\n");
    write_attribute(root, "class/backlight/lm3630a_ledb/brightness", "90\n");

    let axis = detect_brightness_axis_at(root, &AxisOverrides::default()).unwrap();
    assert_eq!(
        axis.path,
        root.join("class/backlight/lm3630a_led/brightness")
    );
    assert_eq!(axis.max_val, 100);
    assert_eq!(read_sysfs_int(&axis.path), Some(0));
}

#[test]
fn brightness_rejects_mxc_even_when_it_is_the_only_candidate() {
    let sandbox = TestSandbox::new("hw_reject_mxc");
    let root = sandbox.root();
    write_attribute(root, "class/backlight/mxc_msp430.0/brightness", "40\n");
    write_attribute(root, "class/backlight/mxc_msp430.0/max_brightness", "100\n");

    assert!(detect_brightness_axis_at(root, &AxisOverrides::default()).is_none());
}

#[test]
fn brightness_rejects_invalid_attributes_and_ranges() {
    let sandbox = TestSandbox::new("hw_invalid_attrs");
    let root = sandbox.root();
    let cases = [
        ("bad_max", "10\n", "0\n"),
        ("negative_max", "10\n", "-1\n"),
        ("nonnumeric_max", "10\n", "invalid\n"),
        ("text_current", "not-a-number\n", "100\n"),
        ("above_max", "11\n", "10\n"),
    ];
    for (device, current, max) in cases {
        write_attribute(
            root,
            &format!("class/backlight/{device}/brightness"),
            current,
        );
        write_attribute(
            root,
            &format!("class/backlight/{device}/max_brightness"),
            max,
        );
    }
    assert!(detect_brightness_axis_at(root, &AxisOverrides::default()).is_none());
}

#[test]
fn generic_brightness_fallback_is_sorted_and_skips_led_channels() {
    let sandbox = TestSandbox::new("hw_generic_fallback");
    let root = sandbox.root();
    write_attribute(root, "class/backlight/zeta/brightness", "5\n");
    write_attribute(root, "class/backlight/alpha/brightness", "6\n");
    write_attribute(root, "class/backlight/lm3630a_leda/brightness", "7\n");
    write_attribute(root, "class/backlight/lm3630a_ledb/brightness", "8\n");

    let axis = detect_brightness_axis_at(root, &AxisOverrides::default()).unwrap();
    assert_eq!(axis.path, root.join("class/backlight/alpha/brightness"));
}

#[test]
fn explicit_brightness_override_wins_and_invalid_configuration_fails_safely() {
    let sandbox = TestSandbox::new("hw_brightness_override");
    let root = sandbox.root();
    let master = write_attribute(root, "class/backlight/lm3630a_led/brightness", "50\n");
    let custom = write_attribute(root, "custom/brightness", "12\n");
    let overrides = AxisOverrides {
        path: Some(custom.clone()),
        max: Some("24".to_owned()),
        inverted: Some(true),
    };
    let axis = detect_brightness_axis_at(root, &overrides).unwrap();
    assert_eq!(axis.path, custom);
    assert_eq!(axis.max_val, 24);
    assert!(axis.inverted);

    let invalid = AxisOverrides {
        path: Some(axis.path.clone()),
        max: Some("0".to_owned()),
        inverted: None,
    };
    assert!(detect_brightness_axis_at(root, &invalid).is_none());
    let invalid_current = AxisOverrides {
        path: Some(master),
        max: Some("invalid".to_owned()),
        inverted: None,
    };
    assert!(detect_brightness_axis_at(root, &invalid_current).is_none());
}

#[test]
fn warmth_detection_does_not_infer_arbitrary_or_mxc_color_attributes() {
    let sandbox = TestSandbox::new("hw_warmth_ignore");
    let root = sandbox.root();
    write_attribute(root, "class/backlight/mxc_msp430.0/color", "5\n");
    write_attribute(root, "class/leds/unrelated-led/color", "5\n");
    write_attribute(root, "class/backlight/lm3630a_led/color", "5\n");

    assert!(detect_warmth_axis_at(root, &AxisOverrides::default()).is_none());
}

#[test]
fn explicit_warmth_override_is_validated_and_keeps_configured_range_and_inversion() {
    let sandbox = TestSandbox::new("hw_warmth_override");
    let root = sandbox.root();
    let path = write_attribute(root, "custom/color", "4\n");
    let overrides = AxisOverrides {
        path: Some(path.clone()),
        max: Some("12".to_owned()),
        inverted: Some(false),
    };
    let axis = detect_warmth_axis_at(root, &overrides).unwrap();
    assert_eq!(axis.path, path);
    assert_eq!(axis.max_val, 12);
    assert!(!axis.inverted);

    fs::write(&axis.path, "not-a-number\n").unwrap();
    assert!(detect_warmth_axis_at(root, &overrides).is_none());
    fs::write(&axis.path, "13\n").unwrap();
    assert!(detect_warmth_axis_at(root, &overrides).is_none());
    let invalid_max = AxisOverrides {
        path: Some(axis.path),
        max: Some("-1".to_owned()),
        inverted: Some(true),
    };
    assert!(detect_warmth_axis_at(root, &invalid_max).is_none());

    let path = write_attribute(root, "custom/default-range", "10\n");
    write_attribute(root, "custom/max_brightness", "20\n");
    let default_range = AxisOverrides {
        path: Some(path),
        max: None,
        inverted: None,
    };
    assert_eq!(
        detect_warmth_axis_at(root, &default_range).unwrap().max_val,
        10
    );
}

#[test]
fn restore_initial_frontlight_restores_modified_axes_only() {
    let sandbox = TestSandbox::new("hw_restore_axes");
    let dir = sandbox.root();
    let b_path = dir.join("brightness");
    let w_path = dir.join("color");

    fs::write(&b_path, "15\n").unwrap();
    fs::write(&w_path, "8\n").unwrap();

    let mut hw = KoboHardware::from_axes(
        Some(SysfsAxis {
            path: b_path.clone(),
            min_val: 0,
            max_val: 100,
            inverted: false,
        }),
        Some(SysfsAxis {
            path: w_path.clone(),
            min_val: 0,
            max_val: 10,
            inverted: true,
        }),
        None,
        None,
    );

    assert_eq!(hw.cached_brightness, 15);
    assert_eq!(hw.cached_warmth, 20);

    // If never modified by Momoji, external changes are untouched on restore
    fs::write(&b_path, "22\n").unwrap();
    hw.restore_initial_frontlight();
    assert_eq!(read_sysfs_int(&b_path), Some(22));
    assert_eq!(read_sysfs_int(&w_path), Some(8));

    // After Momoji modifies brightness & warmth, sleep turns off light and wake restores Momoji's level
    hw.set_frontlight(Some(60), Some(80));
    assert_eq!(read_sysfs_int(&b_path), Some(60));
    assert_eq!(read_sysfs_int(&w_path), Some(2));

    hw.suspend_frontlight();
    let snap = hw.suspended_snapshot.expect("saved suspend snapshot");
    assert_eq!((snap.brightness_pct, snap.warmth_pct), (60, 80));
    assert_eq!((snap.brightness_raw, snap.warmth_raw), (Some(60), Some(2)));
    assert_eq!(read_sysfs_int(&b_path), Some(0));

    hw.resume_frontlight();
    assert_eq!(read_sysfs_int(&b_path), Some(60));
    assert_eq!(read_sysfs_int(&w_path), Some(2));

    // Exiting back to Nickel still restores Nickel's original snapshot (15 / raw 8)
    hw.restore_initial_frontlight();
    assert_eq!(read_sysfs_int(&b_path), Some(15));
    assert_eq!(read_sysfs_int(&w_path), Some(8));
    assert_eq!(hw.cached_brightness, 15);
    assert_eq!(hw.cached_warmth, 20);
}

#[test]
fn unreadable_warmth_is_not_written_during_suspend_or_resume() {
    let sandbox = TestSandbox::new("hw_unreadable_warmth");
    let dir = sandbox.root();
    let b_path = write_attribute(dir, "brightness", "40\n");
    let w_path = write_attribute(dir, "color", "6\n");
    let mut hw = KoboHardware::from_axes(
        Some(SysfsAxis {
            path: b_path.clone(),
            min_val: 0,
            max_val: 100,
            inverted: false,
        }),
        Some(SysfsAxis {
            path: w_path.clone(),
            min_val: 0,
            max_val: 10,
            inverted: true,
        }),
        None,
        None,
    );

    fs::remove_file(&w_path).unwrap();
    hw.suspend_frontlight();
    let snapshot = hw.suspended_snapshot.expect("saved suspend snapshot");
    assert_eq!(snapshot.warmth_raw, None);
    hw.resume_frontlight();
    assert!(!w_path.exists());
}

#[test]
fn read_battery_telemetry_reads_voltage_current_and_handles_missing_files() {
    let sandbox = TestSandbox::new("hw_battery_telemetry");
    let dir = sandbox.root();
    let cap_path = write_attribute(dir, "bat/capacity", "82\n");
    let status_path = write_attribute(dir, "bat/status", "Discharging\n");
    write_attribute(dir, "bat/voltage_now", "3985000\n");
    write_attribute(dir, "bat/current_now", "-145000\n");

    let hw = KoboHardware::from_axes(None, None, Some(cap_path.clone()), Some(status_path));
    assert_eq!(
        hw.read_battery_telemetry(),
        BatteryTelemetry {
            capacity_pct: 82,
            is_charging: false,
            voltage_uv: Some(3_985_000),
            current_ua: Some(-145_000),
        }
    );

    fs::remove_file(dir.join("bat/current_now")).unwrap();
    fs::write(dir.join("bat/status"), "Charging\n").unwrap();
    assert_eq!(
        hw.read_battery_telemetry(),
        BatteryTelemetry {
            capacity_pct: 82,
            is_charging: true,
            voltage_uv: Some(3_985_000),
            current_ua: None,
        }
    );

    let hw_none = KoboHardware::from_axes(None, None, None, None);
    assert_eq!(
        hw_none.read_battery_telemetry(),
        BatteryTelemetry {
            capacity_pct: 0xFF,
            is_charging: false,
            voltage_uv: None,
            current_ua: None,
        }
    );
}

#[test]
fn lm3630a_snapshot_and_write_guards_enforce_combined_current_budget() {
    let assert_safe_budget = |led: i32, leda: i32, ledb: i32| {
        assert_eq!(led, 100);
        assert!(leda > 0 && leda <= 251, "unexpected leda={leda}");
        assert!(ledb > 0 && ledb <= 254, "unexpected ledb={ledb}");
        assert!(
            relative_total_current(leda, ledb) <= 1.08,
            "current={} for ({leda}, {ledb})",
            relative_total_current(leda, ledb)
        );
    };

    // snapshot_lm3630a_raw: over-budget symmetric and asymmetric inputs are scaled down
    // while preserving color-temperature ratio.
    let over_sym = FrontlightSnapshot {
        brightness_pct: 100,
        brightness_raw: Some(100),
        warmth_pct: 50,
        warmth_raw: None,
        led_raw: Some(100),
        leda_raw: Some(251),
        ledb_raw: Some(254),
    };
    let (led, leda, ledb) = snapshot_lm3630a_raw(over_sym, 255, 255);
    assert_safe_budget(led, leda, ledb);
    assert_eq!(infer_warmth_pct(leda, ledb), infer_warmth_pct(251, 254));

    let over_asym = FrontlightSnapshot {
        leda_raw: Some(251),
        ledb_raw: Some(230),
        ..over_sym
    };
    let (led, leda, ledb) = snapshot_lm3630a_raw(over_asym, 255, 255);
    assert_safe_budget(led, leda, ledb);
    assert_eq!(infer_warmth_pct(leda, ledb), infer_warmth_pct(251, 230));

    // Already-safe snapshots are preserved verbatim.
    for (b_led, safe_a, safe_b) in [(80, 226, 229), (50, 180, 185)] {
        let safe = FrontlightSnapshot {
            brightness_pct: b_led as u8,
            brightness_raw: Some(b_led),
            warmth_pct: infer_warmth_pct(safe_a, safe_b),
            warmth_raw: None,
            led_raw: Some(b_led),
            leda_raw: Some(safe_a),
            ledb_raw: Some(safe_b),
        };
        assert!(relative_total_current(safe_a, safe_b) <= 1.08);
        assert_eq!(
            snapshot_lm3630a_raw(safe, 255, 255),
            (b_led, safe_a, safe_b)
        );
    }

    // Off snapshot stays (0, 0, 0) even with retained over-budget channels.
    let off = FrontlightSnapshot {
        brightness_pct: 0,
        brightness_raw: Some(0),
        led_raw: Some(0),
        ..over_sym
    };
    assert_eq!(snapshot_lm3630a_raw(off, 255, 255), (0, 0, 0));

    // write_lm3630a_ordered: over-budget write is clamped, safe write stays exact, led==0 turns off.
    let paths = Lm3630aChannelPaths {
        led: Path::new("led"),
        leda: Path::new("leda"),
        ledb: Path::new("ledb"),
    };
    let mut writes = Vec::new();
    assert!(write_lm3630a_ordered(
        Lm3630aChannelPaths { ..paths },
        Lm3630aWriteSpec {
            current_led: 0,
            target_led: 100,
            target_leda: 251,
            target_ledb: 254,
            force_led: true,
        },
        |path, value| {
            writes.push((path.to_string_lossy().into_owned(), value));
            Ok(())
        },
    ));
    assert_eq!(writes.len(), 3);
    assert_eq!(writes[0].0, "led");
    assert_eq!(writes[1].0, "leda");
    assert_eq!(writes[2].0, "ledb");
    assert_safe_budget(writes[0].1, writes[1].1, writes[2].1);

    writes.clear();
    assert!(write_lm3630a_ordered(
        Lm3630aChannelPaths { ..paths },
        Lm3630aWriteSpec {
            current_led: 0,
            target_led: 80,
            target_leda: 226,
            target_ledb: 229,
            force_led: true,
        },
        |path, value| {
            writes.push((path.to_string_lossy().into_owned(), value));
            Ok(())
        },
    ));
    assert_eq!(
        writes,
        [
            ("led".into(), 80),
            ("leda".into(), 226),
            ("ledb".into(), 229)
        ]
    );

    writes.clear();
    assert!(write_lm3630a_ordered(
        paths,
        Lm3630aWriteSpec {
            current_led: 100,
            target_led: 0,
            target_leda: 251,
            target_ledb: 254,
            force_led: true,
        },
        |path, value| {
            writes.push((path.to_string_lossy().into_owned(), value));
            Ok(())
        },
    ));
    assert_eq!(
        writes,
        [("leda".into(), 0), ("ledb".into(), 0), ("led".into(), 0)]
    );

    // resume_frontlight with over-budget initial snapshot writes <= 1.08.
    let sandbox_resume = TestSandbox::new("hw_resume_budget");
    let mut hw = lm_hardware(sandbox_resume.root(), 100, 251, 254);
    hw.suspend_frontlight();
    hw.resume_frontlight();
    let (led, leda, ledb) = hw.read_lm3630a_raw().expect("lm3630a raw");
    assert_safe_budget(led, leda, ledb);

    // restore_initial_frontlight with over-budget startup state writes <= 1.08.
    let sandbox_restore = TestSandbox::new("hw_restore_budget");
    let mut hw = lm_hardware(sandbox_restore.root(), 100, 251, 254);
    hw.set_frontlight(Some(40), Some(30));
    hw.restore_initial_frontlight();
    let (led, leda, ledb) = hw.read_lm3630a_raw().expect("lm3630a raw");
    assert_safe_budget(led, leda, ledb);
}

#[test]
fn repeated_suspend_and_resume_preserve_snapshot_and_noop() {
    let sandbox = TestSandbox::new("hw_repeat_suspend_resume");
    let mut hw = lm_hardware(sandbox.root(), 50, 190, 175);
    let initial = hw.read_lm3630a_raw().expect("lm3630a raw");

    // Repeated suspend must keep the first pre-suspend snapshot rather than
    // overwriting it with the turned-off (0, 0, 0) state.
    hw.suspend_frontlight();
    assert_eq!(hw.read_lm3630a_raw(), Some((0, 0, 0)));
    hw.suspend_frontlight();
    assert_eq!(hw.read_lm3630a_raw(), Some((0, 0, 0)));

    hw.resume_frontlight();
    assert_eq!(hw.read_lm3630a_raw(), Some(initial));

    // Repeated resume with no snapshot held is a safe no-op.
    hw.set_frontlight(Some(0), None);
    assert_eq!(hw.read_lm3630a_raw(), Some((0, 0, 0)));
    hw.resume_frontlight();
    assert_eq!(hw.read_lm3630a_raw(), Some((0, 0, 0)));
}
