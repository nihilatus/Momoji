use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_test_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "momoji_sys_util_{}_{}_{}",
        tag,
        std::process::id(),
        nanos
    ))
}

#[test]
fn append_path_suffix_preserves_multi_dot_and_non_utf8_names() {
    assert_eq!(
        append_path_suffix(Path::new("/tmp/draft.txt"), ".tmp"),
        PathBuf::from("/tmp/draft.txt.tmp")
    );
    assert_eq!(
        append_path_suffix(Path::new("momoji.conf.bak"), ".tmp"),
        PathBuf::from("momoji.conf.bak.tmp")
    );

    {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let raw = OsStr::from_bytes(b"/tmp/draft_\xff.txt");
        let suffixed = append_path_suffix(Path::new(raw), ".tmp");
        assert_eq!(suffixed.as_os_str().as_bytes(), b"/tmp/draft_\xff.txt.tmp");
    }
}

#[test]
fn parent_dir_or_current_handles_relative_and_nested_paths() {
    assert_eq!(
        parent_dir_or_current(Path::new("file.conf")),
        Path::new(".")
    );
    assert_eq!(
        parent_dir_or_current(Path::new("/a/b.conf")),
        Path::new("/a")
    );
}

#[test]
fn write_atomic_bytes_creates_parents_overwrites_and_leaves_no_tmp() {
    let root = temp_test_dir("write");
    let target = root.join("nested/sub/momoji.conf");
    let tmp = append_path_suffix(&target, ".tmp");

    write_atomic_bytes(&target, b"first=1\n").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"first=1\n");
    assert!(!tmp.exists());

    write_atomic_bytes(&target, b"second=2\n").unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"second=2\n");
    assert!(!tmp.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn write_atomic_with_cleans_up_tmp_and_preserves_existing_on_error() {
    let root = temp_test_dir("err");
    let target = root.join("state.tsv");
    let tmp = append_path_suffix(&target, ".tmp");

    write_atomic_bytes(&target, b"original").unwrap();

    let err = write_atomic_with(&target, |file| {
        file.write_all(b"partial")?;
        Err(io::Error::other("simulated write failure"))
    })
    .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::Other);
    assert_eq!(fs::read(&target).unwrap(), b"original");
    assert!(!tmp.exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn parse_bool_str_and_unset_env_bool_cover_expected_inputs() {
    for truthy in ["1", "true", "TRUE", " Yes ", "oN"] {
        assert_eq!(parse_bool_str(truthy), Some(true), "truthy={:?}", truthy);
    }
    for falsy in ["0", "false", "FALSE", " No ", "OfF"] {
        assert_eq!(parse_bool_str(falsy), Some(false), "falsy={:?}", falsy);
    }
    for invalid in ["", "   ", "2", "maybe", "trueish"] {
        assert_eq!(parse_bool_str(invalid), None, "invalid={:?}", invalid);
        let error = parse_env_bool_value("MOMOJI_TEST_FLAG", invalid)
            .expect_err("invalid set values must be distinguishable from unset");
        assert!(error.contains("MOMOJI_TEST_FLAG"), "{error}");
        assert!(error.contains(&format!("{invalid:?}")), "{error}");
    }

    let missing_key = format!("MOMOJI_UNSET_BOOL_KEY_{}", std::process::id());
    assert_eq!(env_bool_checked(&missing_key), Ok(None));
    assert_eq!(env_bool(&missing_key), None);
    assert!(!env_flag_enabled(&missing_key));
    assert!(env_bool_or(&missing_key, true));
    assert!(!env_bool_or(&missing_key, false));
}

#[test]
fn real_assets_policy_defaults_to_required_and_rejects_invalid_values() {
    assert_eq!(real_assets_required_from_value(None), Ok(true));
    for truthy in ["1", "true", "TRUE", " Yes ", "oN"] {
        assert_eq!(
            real_assets_required_from_value(Some(truthy)),
            Ok(true),
            "truthy={truthy:?}"
        );
    }
    for falsy in ["0", "false", "FALSE", " No ", "OfF"] {
        assert_eq!(
            real_assets_required_from_value(Some(falsy)),
            Ok(false),
            "falsy={falsy:?}"
        );
    }
    for invalid in ["", "2", "maybe", "trueish"] {
        let error = real_assets_required_from_value(Some(invalid))
            .expect_err("invalid real-assets flags must not become an opt-out");
        assert!(error.contains(ENV_REQUIRE_REAL_ASSETS), "{error}");
        assert!(error.contains(&format!("{invalid:?}")), "{error}");
        assert!(error.contains("unset defaults to required"), "{error}");
    }
}

#[test]
fn perf_ms_formats_microseconds_with_integer_math() {
    assert_eq!(PerfMs(Duration::from_micros(0)).to_string(), "0.000ms");
    assert_eq!(PerfMs(Duration::from_micros(42)).to_string(), "0.042ms");
    assert_eq!(
        PerfMs(Duration::from_micros(12_345)).to_string(),
        "12.345ms"
    );
    assert_eq!(perf_us_display(1_005).to_string(), "1.005ms");
    assert_eq!(duration_us(Duration::from_micros(9_876)), 9_876);
}

#[test]
fn perf_body_render_accumulator_tracks_and_resets() {
    perf_reset_body_render();
    assert_eq!(perf_take_body_render(), (0, 0));

    perf_record_body_render(Duration::from_micros(120));
    perf_record_body_render(Duration::from_micros(380));
    assert_eq!(perf_take_body_render(), (500, 2));
    assert_eq!(perf_take_body_render(), (0, 0));

    perf_record_body_render(Duration::from_micros(75));
    perf_reset_body_render();
    assert_eq!(perf_take_body_render(), (0, 0));
}

#[test]
fn system_epoch_secs_nanos_handles_post_and_pre_epoch() {
    assert_eq!(
        system_epoch_secs_nanos(UNIX_EPOCH + Duration::new(1, 500)),
        (1, 500)
    );
    assert_eq!(system_epoch_secs_nanos(UNIX_EPOCH), (0, 0));
    // -1.5s floors to secs=-2 with 500ms nanos; -2.0s stays exact.
    assert_eq!(
        system_epoch_secs_nanos(UNIX_EPOCH - Duration::new(1, 500_000_000)),
        (-2, 500_000_000)
    );
    assert_eq!(
        system_epoch_secs_nanos(UNIX_EPOCH - Duration::new(2, 0)),
        (-2, 0)
    );
}

#[test]
fn diagnose_time_layout_classifies_the_three_clock_layers() {
    // JST: libc offset +9h matches kernel minuteswest=-540.
    assert_eq!(
        diagnose_time_layout(Some(32_400), Some(-540), true),
        TimeLayoutDiagnosis::Consistent
    );
    // Both layers UTC and no zone file: legitimately consistent.
    assert_eq!(
        diagnose_time_layout(Some(0), Some(0), false),
        TimeLayoutDiagnosis::Consistent
    );
    // Zone file present but libc still reports UTC.
    assert_eq!(
        diagnose_time_layout(Some(0), Some(-540), true),
        TimeLayoutDiagnosis::LibcOffsetZeroSuspect
    );
    assert_eq!(
        diagnose_time_layout(Some(0), Some(0), true),
        TimeLayoutDiagnosis::LibcOffsetZeroSuspect
    );
    // libc knows JST but the kernel (FAT driver) is still on UTC.
    assert_eq!(
        diagnose_time_layout(Some(32_400), Some(0), true),
        TimeLayoutDiagnosis::KernelTzMismatch
    );
    assert_eq!(
        diagnose_time_layout(None, Some(-540), true),
        TimeLayoutDiagnosis::LibcUnavailable
    );
    assert_eq!(
        diagnose_time_layout(Some(32_400), None, true),
        TimeLayoutDiagnosis::KernelTzUnavailable
    );
    assert_eq!(
        TimeLayoutDiagnosis::KernelTzMismatch.as_str(),
        "kernel_tz_mismatch"
    );
}

#[test]
fn epoch_from_wall_matches_known_instants() {
    // 1970-01-01 09:00 wall (JST epoch start) is 32400 as-if-UTC.
    assert_eq!(
        epoch_from_wall(&TimeWallClock {
            year: 1970,
            month: 1,
            day: 1,
            hour: 9,
            minute: 0,
            second: 0,
        }),
        32_400
    );
    // 2026-12-18 19:00 wall == 2026-12-18T10:00:00Z == 1797620400.
    assert_eq!(
        epoch_from_wall(&TimeWallClock {
            year: 2026,
            month: 12,
            day: 18,
            hour: 19,
            minute: 0,
            second: 0,
        }),
        1_797_620_400
    );
    assert_eq!(days_from_civil(1970, 1, 1), 0);
}

#[test]
fn describe_etc_localtime_reports_missing_path() {
    let root = temp_test_dir("tzprobe");
    let missing = root.join("localtime");
    assert_eq!(
        describe_etc_localtime(&missing),
        (false, "missing".to_string())
    );
    let _ = fs::remove_dir_all(&root);
}
