use super::*;

#[test]
fn resolve_managed_devices_preserves_duplicate_raw_names_and_restores_known_names() {
    let mut backend = MtkBluedroidBackend::new();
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
