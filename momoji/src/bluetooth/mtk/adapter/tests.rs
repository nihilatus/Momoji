use super::*;
use crate::kernel::NoopHidProbe;
use std::sync::Arc;

#[test]
fn resolve_managed_devices_preserves_duplicate_raw_names_and_restores_known_names() {
    let mut backend = MtkBluedroidBackend::new(Arc::new(NoopHidProbe));
    let initial_sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/duplicate_momoji_jis__paired.dbus.txt",
    );
    let first = backend.resolve_managed_devices(&initial_sample);
    assert_eq!(first.len(), 2);
    assert_eq!(first[0].mac, "5A:11:22:33:44:55");
    assert_eq!(first[0].name, "Momoji JIS KB");
    assert_eq!(first[1].mac, "6B:11:22:33:AA:BB");
    assert_eq!(first[1].name, "Momoji JIS KB");

    let cleared_name_sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/duplicate_momoji_jis__name_cleared.dbus.txt",
    );
    let restored = backend.resolve_managed_devices(&cleared_name_sample);
    assert_eq!(restored.len(), 2);
    assert_eq!(restored[0].mac, "5A:11:22:33:44:55");
    assert_eq!(restored[0].name, "Momoji JIS KB");
    assert_eq!(restored[1].mac, "6B:11:22:33:AA:BB");
    assert_eq!(restored[1].name, "Momoji JIS KB");
}

struct FakePowerOnRecovery {
    ask_results: Vec<Result<(), DbusError>>,
    powered_results: Vec<bool>,
    stop_result: bool,
    cancelled: bool,
    ask_calls: usize,
    powered_calls: usize,
    stop_calls: usize,
    diagnostic_calls: usize,
}

impl FakePowerOnRecovery {
    fn new(
        ask_results: Vec<Result<(), DbusError>>,
        powered_results: Vec<bool>,
    ) -> FakePowerOnRecovery {
        FakePowerOnRecovery {
            ask_results,
            powered_results,
            stop_result: true,
            cancelled: false,
            ask_calls: 0,
            powered_calls: 0,
            stop_calls: 0,
            diagnostic_calls: 0,
        }
    }
}

impl PowerOnRecoveryOps for FakePowerOnRecovery {
    fn is_cancelled(&mut self) -> bool {
        self.cancelled
    }

    fn ask_mtk_power_on(&mut self) -> Result<(), DbusError> {
        let result = self
            .ask_results
            .get(self.ask_calls)
            .cloned()
            .unwrap_or(Ok(()));
        self.ask_calls += 1;
        result
    }

    fn powered_within(&mut self, _limit: Duration) -> bool {
        let result = self
            .powered_results
            .get(self.powered_calls)
            .copied()
            .unwrap_or(true);
        self.powered_calls += 1;
        result
    }

    fn stop_mtk_processes(&mut self) -> bool {
        self.stop_calls += 1;
        self.stop_result
    }

    fn log_wmt_diagnostics(&mut self) {
        self.diagnostic_calls += 1;
    }
}

#[test]
fn power_on_timeout_stops_daemons_and_retries_once() {
    let mut ops = FakePowerOnRecovery::new(vec![Err(DbusError::Timeout(None)), Ok(())], vec![true]);

    assert_eq!(run_power_on_with_recovery(&mut ops), Ok(()));
    assert_eq!(ops.ask_calls, 2);
    assert_eq!(ops.stop_calls, 1);
    assert_eq!(ops.powered_calls, 1);
}

#[test]
fn power_on_cancellation_skips_daemon_restart_and_retry() {
    let mut ops = FakePowerOnRecovery::new(vec![Err(DbusError::Cancelled), Ok(())], vec![]);
    ops.stop_result = false;

    assert_eq!(
        run_power_on_with_recovery(&mut ops),
        Err(PowerOnError::Cancelled)
    );
    assert_eq!(ops.ask_calls, 1);
    assert_eq!(ops.stop_calls, 0);
    assert_eq!(ops.powered_calls, 0);
    assert_eq!(ops.diagnostic_calls, 0);
}

#[test]
fn cancelled_power_on_retry_skips_additional_diagnostics() {
    let mut ops = FakePowerOnRecovery::new(
        vec![Err(DbusError::Timeout(None)), Err(DbusError::Cancelled)],
        vec![],
    );

    assert_eq!(
        run_power_on_with_recovery(&mut ops),
        Err(PowerOnError::Cancelled)
    );
    assert_eq!(ops.ask_calls, 2);
    assert_eq!(ops.stop_calls, 1);
    assert_eq!(ops.diagnostic_calls, 1);
}

#[test]
fn powered_false_after_successful_request_triggers_recovery() {
    let mut ops = FakePowerOnRecovery::new(vec![Ok(()), Ok(())], vec![false, true]);

    assert_eq!(run_power_on_with_recovery(&mut ops), Ok(()));
    assert_eq!(ops.ask_calls, 2);
    assert_eq!(ops.stop_calls, 1);
    assert_eq!(ops.powered_calls, 2);
}

#[test]
fn unkillable_daemons_abort_power_on_retry() {
    let mut ops = FakePowerOnRecovery::new(vec![Err(DbusError::Timeout(None)), Ok(())], vec![]);
    ops.stop_result = false;

    assert_eq!(
        run_power_on_with_recovery(&mut ops),
        Err(PowerOnError::DaemonsUnresponsive)
    );
    assert_eq!(ops.ask_calls, 1);
    assert_eq!(ops.stop_calls, 1);
    assert_eq!(ops.powered_calls, 0);
}

#[test]
fn power_on_recovery_is_bounded_to_one_retry() {
    let mut ops = FakePowerOnRecovery::new(
        vec![
            Err(DbusError::Timeout(None)),
            Err(DbusError::Other("still spinning".to_string())),
            Ok(()),
        ],
        vec![],
    );

    assert_eq!(
        run_power_on_with_recovery(&mut ops),
        Err(PowerOnError::Dbus(DbusError::Other(
            "still spinning".to_string()
        )))
    );
    assert_eq!(ops.ask_calls, 2);
    assert_eq!(ops.stop_calls, 1);
    assert_eq!(ops.powered_calls, 0);
}

struct TempBtConfig {
    path: std::path::PathBuf,
}

impl TempBtConfig {
    fn new(tag: &str, contents: &[u8]) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "momoji-bt-adapter-{}-{}-{}",
            std::process::id(),
            NEXT_ID.fetch_add(1, Ordering::Relaxed),
            tag
        ));
        std::fs::write(&path, contents).expect("write temp bt_config");
        Self { path }
    }

    fn overwrite(&self, contents: &[u8]) {
        std::fs::write(&self.path, contents).expect("overwrite temp bt_config");
    }

    fn remove(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Drop for TempBtConfig {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn dbus_device_block(mac: &str, alias: &str, name: &str, paired: bool, connected: bool) -> String {
    let path_mac = mac.replace(':', "_");
    format!(
        r#"
      dict entry(
         object path "/org/bluez/hci0/dev_{path_mac}"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant string "{mac}"
                  )
                  dict entry(
                     string "Alias"
                     variant string "{alias}"
                  )
                  dict entry(
                     string "Name"
                     variant string "{name}"
                  )
                  dict entry(
                     string "Paired"
                     variant boolean {paired}
                  )
                  dict entry(
                     string "Connected"
                     variant boolean {connected}
                  )
               ]
            )
         ]
      )
"#
    )
}

#[test]
fn bt_config_fallback_restores_cleared_name_on_cold_start_and_ignores_adapter() {
    let cfg = TempBtConfig::new(
        "cold-start",
        b"[Adapter]\nName = Local Kobo\nLE_LOCAL_KEY_IRK = SYNTHETIC_TEST_KEY\n\
          [d1:23:45:67:89:72]\nName = MOBO K2TF83J\nLinkKey = SYNTHETIC_LINK_KEY\n",
    );
    let mut backend = MtkBluedroidBackend::with_bt_config_path(cfg.path.clone());
    let sample = format!(
        "{}{}",
        dbus_device_block("D1:23:45:67:89:72", "", "", true, true),
        dbus_device_block("AA:BB:CC:DD:EE:FF", "", "", true, false),
    );
    let devices = backend.resolve_managed_devices(&sample);
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].mac, "D1:23:45:67:89:72");
    assert_eq!(devices[0].name, "MOBO K2TF83J");
    assert_eq!(devices[1].mac, "AA:BB:CC:DD:EE:FF");
    assert_eq!(devices[1].name, "AA:BB:CC:DD:EE:FF");
    assert!(!backend.known_names.contains_key("D1:23:45:67:89:72"));
}

#[test]
fn display_name_resolution_follows_full_priority_order() {
    let cfg = TempBtConfig::new(
        "priority",
        b"[11:11:11:11:11:01]\nName = Config Alias\n\
          [11:11:11:11:11:02]\nName = Config Name\n\
          [11:11:11:11:11:03]\nName = Config Cached\n\
          [11:11:11:11:11:04]\nName = Config Fallback\n",
    );
    let mut backend = MtkBluedroidBackend::with_bt_config_path(cfg.path.clone());
    backend
        .known_names
        .insert("11:11:11:11:11:03".to_string(), "Cached Name".to_string());

    let sample = format!(
        "{}{}{}{}{}",
        dbus_device_block("11:11:11:11:11:01", "Live Alias", "Live Name", true, false),
        dbus_device_block("11:11:11:11:11:02", "", "Live Name", true, false),
        dbus_device_block("11:11:11:11:11:03", "", "", true, false),
        dbus_device_block("11:11:11:11:11:04", "", "", true, false),
        dbus_device_block("11:11:11:11:11:05", "", "", true, false),
    );
    let devices = backend.resolve_managed_devices(&sample);
    let by_mac: HashMap<&str, &str> = devices
        .iter()
        .map(|d| (d.mac.as_str(), d.name.as_str()))
        .collect();
    assert_eq!(by_mac.get("11:11:11:11:11:01"), Some(&"Live Alias"));
    assert_eq!(by_mac.get("11:11:11:11:11:02"), Some(&"Live Name"));
    assert_eq!(by_mac.get("11:11:11:11:11:03"), Some(&"Cached Name"));
    assert_eq!(by_mac.get("11:11:11:11:11:04"), Some(&"Config Fallback"));
    assert_eq!(by_mac.get("11:11:11:11:11:05"), Some(&"11:11:11:11:11:05"));
    assert!(!backend.known_names.contains_key("11:11:11:11:11:04"));
}

#[test]
fn stale_bt_config_is_overridden_by_live_name_and_not_cached_in_known_names() {
    let cfg = TempBtConfig::new("stale", b"[d1:23:45:67:89:72]\nName = Old Config Name\n");
    let mut backend = MtkBluedroidBackend::with_bt_config_path(cfg.path.clone());

    let cleared = dbus_device_block("D1:23:45:67:89:72", "", "", true, false);
    assert_eq!(
        backend.resolve_managed_devices(&cleared)[0].name,
        "Old Config Name"
    );

    // Updating or removing bt_config.conf takes effect immediately because fallback is not cached.
    cfg.overwrite(b"[d1:23:45:67:89:72]\nName = New Config Name\n");
    assert_eq!(
        backend.resolve_managed_devices(&cleared)[0].name,
        "New Config Name"
    );
    cfg.remove();
    assert_eq!(
        backend.resolve_managed_devices(&cleared)[0].name,
        "D1:23:45:67:89:72"
    );

    // Once D-Bus reports a live name, it overrides bt_config.conf and persists in known_names.
    cfg.overwrite(b"[d1:23:45:67:89:72]\nName = Stale Config Name\n");
    let live = dbus_device_block("D1:23:45:67:89:72", "", "Fresh Live Name", true, false);
    assert_eq!(
        backend.resolve_managed_devices(&live)[0].name,
        "Fresh Live Name"
    );
    assert_eq!(
        backend.resolve_managed_devices(&cleared)[0].name,
        "Fresh Live Name"
    );
}

#[test]
fn missing_or_malformed_bt_config_falls_back_to_address() {
    let missing_path = std::env::temp_dir().join(format!(
        "momoji-bt-adapter-missing-{}-conf",
        std::process::id()
    ));
    let mut backend = MtkBluedroidBackend::with_bt_config_path(missing_path);
    let sample = dbus_device_block("D1:23:45:67:89:72", "", "", true, false);
    assert_eq!(
        backend.resolve_managed_devices(&sample)[0].name,
        "D1:23:45:67:89:72"
    );

    let malformed = TempBtConfig::new("malformed", b"[d1:23:45:67:89:72\nName = Broken\n");
    let mut backend_malformed = MtkBluedroidBackend::with_bt_config_path(malformed.path.clone());
    assert_eq!(
        backend_malformed.resolve_managed_devices(&sample)[0].name,
        "D1:23:45:67:89:72"
    );
}

#[test]
fn sorting_reflects_names_restored_from_bt_config() {
    let cfg = TempBtConfig::new(
        "sort",
        b"[00:00:00:00:00:01]\nName = Zeta KB\n\
          [00:00:00:00:00:02]\nName = Alpha KB\n",
    );
    let mut backend = MtkBluedroidBackend::with_bt_config_path(cfg.path.clone());
    let sample = format!(
        "{}{}",
        dbus_device_block("00:00:00:00:00:01", "", "", true, false),
        dbus_device_block("00:00:00:00:00:02", "", "", true, false),
    );
    let devices = backend.resolve_managed_devices(&sample);
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].name, "Alpha KB");
    assert_eq!(devices[1].name, "Zeta KB");
}

struct FakePowerOffOps {
    bus_running: bool,
    cancelled: bool,
    powered_state: Result<bool, DbusError>,
    set_powered_false_res: Result<(), DbusError>,
    bluedroid_off_res: Result<(), DbusError>,
    calls: Vec<&'static str>,
}

impl FakePowerOffOps {
    fn active_ok() -> Self {
        Self {
            bus_running: true,
            cancelled: false,
            powered_state: Ok(true),
            set_powered_false_res: Ok(()),
            bluedroid_off_res: Ok(()),
            calls: Vec::new(),
        }
    }
}

impl PowerOffOps for FakePowerOffOps {
    fn is_cancelled(&mut self) -> bool {
        self.cancelled
    }

    fn is_bus_running(&mut self) -> bool {
        self.bus_running
    }

    fn unregister_agent(&mut self) {
        self.calls.push("unregister_agent");
    }

    fn query_powered_state(&mut self) -> Result<bool, DbusError> {
        self.calls.push("query_powered_state");
        self.powered_state.clone()
    }

    fn disable_discoverable_and_discovery(&mut self) {
        self.calls.push("disable_discoverable_and_discovery");
    }

    fn set_powered_false(&mut self) -> Result<(), DbusError> {
        self.calls.push("set_powered_false");
        self.set_powered_false_res.clone()
    }

    fn call_bluedroid_off(&mut self) -> Result<(), DbusError> {
        self.calls.push("call_bluedroid_off");
        self.bluedroid_off_res.clone()
    }
}

#[test]
fn power_off_sequence_skips_all_calls_when_bus_not_running() {
    let mut ops = FakePowerOffOps {
        bus_running: false,
        ..FakePowerOffOps::active_ok()
    };
    assert!(!run_power_off_sequence(&mut ops));
    assert!(ops.calls.is_empty());
}

#[test]
fn power_off_sequence_skips_redundant_off_calls_when_already_powered_false() {
    let mut ops = FakePowerOffOps {
        powered_state: Ok(false),
        ..FakePowerOffOps::active_ok()
    };
    assert!(!run_power_off_sequence(&mut ops));
    assert_eq!(ops.calls, ["query_powered_state"]);
}

#[test]
fn power_off_sequence_runs_full_shutdown_when_powered_true() {
    let mut ops = FakePowerOffOps::active_ok();
    assert!(!run_power_off_sequence(&mut ops));
    assert_eq!(
        ops.calls,
        [
            "query_powered_state",
            "unregister_agent",
            "disable_discoverable_and_discovery",
            "set_powered_false",
            "call_bluedroid_off",
        ]
    );
}

#[test]
fn power_off_sequence_escalates_on_off_timeout_or_query_error() {
    let mut off_timeout = FakePowerOffOps {
        bluedroid_off_res: Err(DbusError::Timeout(None)),
        ..FakePowerOffOps::active_ok()
    };
    assert!(run_power_off_sequence(&mut off_timeout));

    let mut query_timeout = FakePowerOffOps {
        powered_state: Err(DbusError::Timeout(None)),
        ..FakePowerOffOps::active_ok()
    };
    assert!(run_power_off_sequence(&mut query_timeout));
    assert_eq!(query_timeout.calls, ["query_powered_state"]);
}

#[test]
fn power_off_sequence_does_not_escalate_when_cancelled() {
    let mut ops = FakePowerOffOps {
        cancelled: true,
        ..FakePowerOffOps::active_ok()
    };
    assert!(!run_power_off_sequence(&mut ops));
    assert!(ops.calls.is_empty());
}
