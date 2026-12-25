use super::*;
use crate::bluetooth::reconnect::ReconnectState;
use crate::kernel::{NoopHidProbe, SysfsKeyboardNode};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Default)]
struct FakePostPairAclRetryOps {
    cancelled: bool,
    wait_disconnected_result: bool,
    hid_ready: bool,
    cancel_after_disconnect: bool,
    cancel_after_wait_disconnected: bool,
    cancel_after_settle: bool,
    cancel_after_reconnect: bool,
    reconnect_error: Option<ConnectError>,
    calls: Vec<&'static str>,
}

impl PostPairAclRetryOps for FakePostPairAclRetryOps {
    fn is_cancelled(&mut self) -> bool {
        self.cancelled
    }

    fn disconnect(&mut self) {
        self.calls.push("disconnect");
        if self.cancel_after_disconnect {
            self.cancelled = true;
        }
    }

    fn wait_disconnected(&mut self) -> bool {
        self.calls.push("wait_disconnected");
        if self.cancel_after_wait_disconnected {
            self.cancelled = true;
        }
        self.wait_disconnected_result
    }

    fn settle_after_disconnect(&mut self) {
        self.calls.push("settle");
        if self.cancel_after_settle {
            self.cancelled = true;
        }
    }

    fn reconnect(&mut self) -> Result<(), ConnectError> {
        self.calls.push("reconnect");
        if self.cancel_after_reconnect {
            self.cancelled = true;
        }
        match &self.reconnect_error {
            Some(err) => Err(err.clone()),
            None => Ok(()),
        }
    }

    fn wait_for_hid(&mut self) -> bool {
        self.calls.push("wait_for_hid");
        self.hid_ready
    }
}

#[test]
fn duplicate_name_devices_keep_raw_name_across_query_connect_outcome_rpa_and_adoption() {
    let mut backend = MtkBluedroidBackend::new(Arc::new(NoopHidProbe));
    let sample = momoji_test_support::fixture_text(
        "bluetooth/managed_objects/duplicate_momoji_jis__paired.dbus.txt",
    );
    let devices = backend.resolve_managed_devices(&sample);
    assert_eq!(devices.len(), 2);
    assert_eq!(devices[0].name, "Momoji JIS KB");
    assert_eq!(devices[1].name, "Momoji JIS KB");

    let outcome = build_connect_outcome(&devices, "5A:11:22:33:44:55", true);
    assert_eq!(outcome.mac, "5A:11:22:33:44:55");
    assert_eq!(outcome.name.as_deref(), Some("Momoji JIS KB"));
    assert!(outcome.paired);

    let connected_devices: Vec<(String, String)> = devices
        .iter()
        .filter(|device| device.connected)
        .map(|device| (device.mac.clone(), device.name.clone()))
        .collect();
    let nodes = [SysfsKeyboardNode {
        name: "Momoji JIS KB".to_string(),
        uniq: None,
        phys: None,
        sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input3/event3"),
    }];
    assert!(has_keyboard_for_device(
        "5A:11:22:33:44:55",
        &connected_devices,
        &nodes
    ));

    let rpa_rotated = vec![BtDeviceRow {
        mac: "DE:AD:BE:EF:00:01".to_string(),
        name: "Momoji JIS KB".to_string(),
        paired: true,
        connected: false,
        is_hid_candidate: true,
        is_keyboard_hint: true,
    }];
    assert_eq!(
        find_reconnect_candidate(&rpa_rotated, "5A:11:22:33:44:55", outcome.name.as_deref())
            .map(|dev| dev.mac.as_str()),
        Some("DE:AD:BE:EF:00:01")
    );

    let mut reconnect = ReconnectState {
        want_mac: Some("OLD:MAC:00:00:00:01".to_string()),
        want_name: outcome.name.clone(),
        prefer_live_adoption: true,
        evdev_connected: true,
        ..ReconnectState::default()
    };
    let adopted = reconnect.adopt_connected_device(&devices, &nodes);
    assert_eq!(
        adopted
            .as_ref()
            .map(|dev| (dev.mac.as_str(), dev.name.as_str())),
        Some(("5A:11:22:33:44:55", "Momoji JIS KB"))
    );
    assert_eq!(reconnect.want_mac.as_deref(), Some("5A:11:22:33:44:55"));
    assert_eq!(reconnect.want_name.as_deref(), Some("Momoji JIS KB"));
}

#[test]
fn map_connect_error_auth_failed_uses_raw_reason_once_without_context_prefix() {
    // Auth marker sits on the second line / past 60 chars: classification
    // already happened on the untruncated raw_reason, so the typed
    // variant maps to BondInvalid regardless of what survives truncation.
    let raw_reason = format!(
        "Error org.bluez.Error.Failed: {}\nPin or Key Missing",
        "x".repeat(70)
    );
    let outcome = map_connect_error_to_auto_reconnect(
        "AA:BB:CC:DD:EE:FF",
        false,
        ConnectError::AuthFailed {
            context: "接続できません",
            raw_reason: raw_reason.clone(),
        },
    );
    match outcome {
        AutoReconnectOutcome::BondInvalid { mac, reason } => {
            assert_eq!(mac, "AA:BB:CC:DD:EE:FF");
            // Exactly one short_err application on the raw reason:
            // no "接続できません: " prefix consuming the 60-char budget.
            assert_eq!(reason, short_err(&raw_reason));
            assert!(!reason.starts_with("接続できません"));
            assert_eq!(reason.chars().count(), 60);
        }
        other => panic!("expected BondInvalid, got {other:?}"),
    }

    // Manual-connect wording still goes through to_user_message with the
    // context prefix and a single short_err on the raw reason.
    let err = ConnectError::AuthFailed {
        context: "ペアリング失敗",
        raw_reason: raw_reason.clone(),
    };
    assert_eq!(
        err.to_user_message(),
        format!("ペアリング失敗: {}", short_err(&raw_reason))
    );
}

#[test]
fn map_connect_error_hid_cancelled_and_other_do_not_depend_on_japanese_text() {
    match map_connect_error_to_auto_reconnect(
        "AA:BB:CC:DD:EE:FF",
        false,
        ConnectError::HidNotEstablished,
    ) {
        AutoReconnectOutcome::HidNotEstablished { mac } => {
            assert_eq!(mac, "AA:BB:CC:DD:EE:FF");
        }
        other => panic!("expected HidNotEstablished, got {other:?}"),
    }
    // The typed variant's outward wording is unchanged.
    assert_eq!(
        ConnectError::HidNotEstablished.to_user_message(),
        "HID未確立（対象デバイスのキーボード入力を確認できません）"
    );

    assert!(matches!(
        map_connect_error_to_auto_reconnect("AA:BB:CC:DD:EE:FF", false, ConnectError::Cancelled),
        AutoReconnectOutcome::Cancelled
    ));

    // Cancellation flag takes precedence, mirroring the legacy guard order.
    assert!(matches!(
        map_connect_error_to_auto_reconnect(
            "AA:BB:CC:DD:EE:FF",
            true,
            ConnectError::AuthFailed {
                context: "接続できません",
                raw_reason: "Pin or Key Missing".to_string(),
            }
        ),
        AutoReconnectOutcome::Cancelled
    ));

    match map_connect_error_to_auto_reconnect(
        "AA:BB:CC:DD:EE:FF",
        false,
        ConnectError::Other("タイムアウト".to_string()),
    ) {
        AutoReconnectOutcome::NotReady(msg) => assert_eq!(msg, "タイムアウト"),
        other => panic!("expected NotReady, got {other:?}"),
    }
    assert_eq!(
        ConnectError::Cancelled.to_user_message(),
        "キャンセルされました"
    );
}

#[test]
fn post_pair_acl_retry_runs_once_and_accepts_hid_after_reconnect() {
    let mut ops = FakePostPairAclRetryOps {
        wait_disconnected_result: true,
        hid_ready: true,
        ..FakePostPairAclRetryOps::default()
    };

    assert_eq!(
        run_post_pair_acl_retry_once(&mut ops, true, false, false),
        Ok(true)
    );
    assert_eq!(
        ops.calls,
        [
            "disconnect",
            "wait_disconnected",
            "settle",
            "reconnect",
            "wait_for_hid"
        ]
    );
}

#[test]
fn post_pair_acl_retry_skips_already_paired_or_ready_connections() {
    let mut already_paired = FakePostPairAclRetryOps::default();
    assert_eq!(
        run_post_pair_acl_retry_once(&mut already_paired, false, false, false),
        Ok(false)
    );
    assert!(already_paired.calls.is_empty());

    let mut already_ready = FakePostPairAclRetryOps::default();
    assert_eq!(
        run_post_pair_acl_retry_once(&mut already_ready, true, true, false),
        Ok(true)
    );
    assert!(already_ready.calls.is_empty());
}

#[test]
fn post_pair_acl_retry_never_disconnects_when_another_uhid_keyboard_is_active() {
    let mut ops = FakePostPairAclRetryOps::default();
    assert_eq!(
        run_post_pair_acl_retry_once(&mut ops, true, false, true),
        Ok(false)
    );
    assert!(ops.calls.is_empty());
}

#[test]
fn post_pair_acl_retry_cancellation_prevents_or_stops_reconnect() {
    let mut initially_cancelled = FakePostPairAclRetryOps {
        cancelled: true,
        ..FakePostPairAclRetryOps::default()
    };
    assert_eq!(
        run_post_pair_acl_retry_once(&mut initially_cancelled, true, false, false),
        Err(ConnectError::Cancelled)
    );
    assert!(initially_cancelled.calls.is_empty());

    for (cancel_after_disconnect, cancel_after_wait_disconnected, expected_calls) in [
        (true, false, vec!["disconnect"]),
        (false, true, vec!["disconnect", "wait_disconnected"]),
    ] {
        let mut ops = FakePostPairAclRetryOps {
            wait_disconnected_result: true,
            cancel_after_disconnect,
            cancel_after_wait_disconnected,
            ..FakePostPairAclRetryOps::default()
        };
        assert_eq!(
            run_post_pair_acl_retry_once(&mut ops, true, false, false),
            Err(ConnectError::Cancelled)
        );
        assert_eq!(ops.calls, expected_calls);
        assert!(!ops.calls.contains(&"reconnect"));
    }

    let mut cancelled_during_reconnect = FakePostPairAclRetryOps {
        wait_disconnected_result: true,
        cancel_after_reconnect: true,
        ..FakePostPairAclRetryOps::default()
    };
    assert_eq!(
        run_post_pair_acl_retry_once(&mut cancelled_during_reconnect, true, false, false),
        Err(ConnectError::Cancelled)
    );
    assert_eq!(
        cancelled_during_reconnect.calls,
        ["disconnect", "wait_disconnected", "settle", "reconnect"]
    );
}

#[test]
fn post_pair_acl_retry_cancellation_during_settle_prevents_reconnect() {
    let mut ops = FakePostPairAclRetryOps {
        wait_disconnected_result: true,
        cancel_after_settle: true,
        ..FakePostPairAclRetryOps::default()
    };
    assert_eq!(
        run_post_pair_acl_retry_once(&mut ops, true, false, false),
        Err(ConnectError::Cancelled)
    );
    assert_eq!(ops.calls, ["disconnect", "wait_disconnected", "settle"]);
}

#[test]
fn post_pair_acl_retry_does_not_reconnect_until_disconnect_is_observed() {
    let mut ops = FakePostPairAclRetryOps {
        wait_disconnected_result: false,
        hid_ready: true,
        ..FakePostPairAclRetryOps::default()
    };

    assert_eq!(
        run_post_pair_acl_retry_once(&mut ops, true, false, false),
        Err(ConnectError::HidNotEstablished)
    );
    assert_eq!(ops.calls, ["disconnect", "wait_disconnected"]);
}

#[test]
fn post_pair_acl_retry_is_bounded_to_one_attempt_when_hid_stays_missing() {
    let mut ops = FakePostPairAclRetryOps {
        wait_disconnected_result: true,
        hid_ready: false,
        ..FakePostPairAclRetryOps::default()
    };

    assert_eq!(
        run_post_pair_acl_retry_once(&mut ops, true, false, false),
        Err(ConnectError::HidNotEstablished)
    );
    assert_eq!(
        ops.calls,
        [
            "disconnect",
            "wait_disconnected",
            "settle",
            "reconnect",
            "wait_for_hid"
        ]
    );
    assert_eq!(
        ops.calls
            .iter()
            .filter(|call| **call == "reconnect")
            .count(),
        1
    );
}

#[test]
fn post_pair_acl_retry_propagates_auth_failure_without_waiting_for_hid() {
    let auth_failed = ConnectError::AuthFailed {
        context: "接続できません",
        raw_reason: "Pin or Key Missing".to_string(),
    };
    let mut ops = FakePostPairAclRetryOps {
        wait_disconnected_result: true,
        hid_ready: true,
        reconnect_error: Some(auth_failed.clone()),
        ..FakePostPairAclRetryOps::default()
    };

    assert_eq!(
        run_post_pair_acl_retry_once(&mut ops, true, false, false),
        Err(auth_failed)
    );
    assert_eq!(
        ops.calls,
        ["disconnect", "wait_disconnected", "settle", "reconnect"]
    );
    assert!(!ops.calls.contains(&"wait_for_hid"));
}

#[test]
fn bt_config_restored_name_flows_to_connect_outcome_rpa_match_and_adoption() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_ID: AtomicU64 = AtomicU64::new(0);
    let cfg_path = std::env::temp_dir().join(format!(
        "momoji-bt-connect-{}-{}-bt_config.conf",
        std::process::id(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(
        &cfg_path,
        b"[d1:23:45:67:89:72]\nName = MOBO K2TF83J\nLinkKey = SYNTHETIC_LINK_KEY\n",
    )
    .expect("write temp bt_config");

    let sample = r#"
      dict entry(
         object path "/org/bluez/hci0/dev_D1_23_45_67_89_72"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant string "D1:23:45:67:89:72"
                  )
                  dict entry(
                     string "Alias"
                     variant string ""
                  )
                  dict entry(
                     string "Name"
                     variant string ""
                  )
                  dict entry(
                     string "Paired"
                     variant boolean true
                  )
                  dict entry(
                     string "Connected"
                     variant boolean true
                  )
               ]
            )
         ]
      )
"#;
    let mut backend = MtkBluedroidBackend::with_bt_config_path(cfg_path.clone());
    let devices = backend.resolve_managed_devices(sample);
    let _ = std::fs::remove_file(&cfg_path);

    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].name, "MOBO K2TF83J");

    let outcome = build_connect_outcome(&devices, "D1:23:45:67:89:72", true);
    assert_eq!(outcome.name.as_deref(), Some("MOBO K2TF83J"));

    assert_eq!(
        find_reconnect_candidate(&devices, "AA:BB:CC:DD:EE:FF", Some("MOBO K2TF83J"))
            .map(|dev| dev.mac.as_str()),
        Some("D1:23:45:67:89:72")
    );

    let nodes = [SysfsKeyboardNode {
        name: "MOBO K2TF83J".to_string(),
        uniq: Some("72:89:67:45:23:D1".to_string()),
        phys: None,
        sysfs_path: PathBuf::from("/sys/devices/virtual/misc/uhid/input/input7/event3"),
    }];
    let mut reconnect = ReconnectState {
        want_mac: None,
        want_name: Some("MOBO K2TF83J".to_string()),
        allow_adopt: true,
        evdev_connected: true,
        ..ReconnectState::default()
    };
    let _ = reconnect.adopt_connected_device(&devices, &nodes);
    assert_eq!(reconnect.want_mac.as_deref(), Some("D1:23:45:67:89:72"));
    assert_eq!(reconnect.want_name.as_deref(), Some("MOBO K2TF83J"));
}

struct FakeUnpairedConnectFlowOps {
    cancelled: bool,
    snapshot_macs: HashSet<String>,
    direct_outcome: Result<DirectConnectOutcome, ConnectError>,
    fallback_completion: PairCompletion,
    ensure_paired_outcome: Result<PairOutcome, ConnectError>,
    calls: Vec<&'static str>,
    received_pre_pair: Option<HashSet<String>>,
}

impl UnpairedConnectFlowOps for FakeUnpairedConnectFlowOps {
    fn is_cancelled(&mut self) -> bool {
        self.cancelled
    }

    fn snapshot_paired_macs(&mut self) -> HashSet<String> {
        self.calls.push("snapshot_paired_macs");
        self.snapshot_macs.clone()
    }

    fn try_direct_unpaired_connect(&mut self) -> Result<DirectConnectOutcome, ConnectError> {
        self.calls.push("try_direct_unpaired_connect");
        self.direct_outcome.clone()
    }

    fn inspect_pair_completion(&mut self, pre_pair_paired: &HashSet<String>) -> PairCompletion {
        self.calls.push("inspect_pair_completion");
        self.received_pre_pair = Some(pre_pair_paired.clone());
        self.fallback_completion.clone()
    }

    fn clear_pairing_prompt(&mut self) {
        self.calls.push("clear_pairing_prompt");
    }

    fn ensure_paired(
        &mut self,
        pre_pair_paired: &HashSet<String>,
    ) -> Result<PairOutcome, ConnectError> {
        self.calls.push("ensure_paired");
        self.received_pre_pair = Some(pre_pair_paired.clone());
        self.ensure_paired_outcome.clone()
    }
}

#[test]
fn unpaired_ble_rpa_snapshots_before_direct_connect_and_skips_redundant_pair() {
    let pre_existing = HashSet::from(["00:11:22:33:44:55".to_string()]);
    let mut ops = FakeUnpairedConnectFlowOps {
        cancelled: false,
        snapshot_macs: pre_existing.clone(),
        direct_outcome: Ok(DirectConnectOutcome::FallBackToPair),
        fallback_completion: PairCompletion::Resolved("A1:B2:C3:D4:E5:F6".to_string()),
        ensure_paired_outcome: Ok(PairOutcome {
            just_paired: false,
            resolved_mac: None,
        }),
        calls: Vec::new(),
        received_pre_pair: None,
    };

    let step = run_unpaired_connect_step(&mut ops, false, "53:43:4E:1F:39:49").unwrap();
    assert_eq!(
        ops.calls,
        [
            "snapshot_paired_macs",
            "try_direct_unpaired_connect",
            "inspect_pair_completion",
            "clear_pairing_prompt",
        ]
    );
    assert_eq!(ops.received_pre_pair, Some(pre_existing.clone()));
    match step {
        UnpairedConnectStep::NeedsDbusConnect {
            pre_pair_paired,
            pair_outcome,
        } => {
            assert_eq!(pre_pair_paired, pre_existing);
            assert_eq!(
                pair_outcome,
                PairOutcome {
                    just_paired: true,
                    resolved_mac: Some("A1:B2:C3:D4:E5:F6".to_string()),
                }
            );
        }
        UnpairedConnectStep::ConnectedDirectly => panic!("expected NeedsDbusConnect"),
    }
}

#[test]
fn unpaired_fallback_pending_passes_pre_direct_snapshot_to_ensure_paired() {
    let pre_existing = HashSet::from(["00:11:22:33:44:55".to_string()]);
    let mut ops = FakeUnpairedConnectFlowOps {
        cancelled: false,
        snapshot_macs: pre_existing.clone(),
        direct_outcome: Ok(DirectConnectOutcome::FallBackToPair),
        fallback_completion: PairCompletion::Pending,
        ensure_paired_outcome: Ok(PairOutcome {
            just_paired: true,
            resolved_mac: None,
        }),
        calls: Vec::new(),
        received_pre_pair: None,
    };

    let step = run_unpaired_connect_step(&mut ops, false, "53:43:4E:1F:39:49").unwrap();
    assert_eq!(
        ops.calls,
        [
            "snapshot_paired_macs",
            "try_direct_unpaired_connect",
            "inspect_pair_completion",
            "ensure_paired",
        ]
    );
    assert_eq!(ops.received_pre_pair, Some(pre_existing.clone()));
    assert!(matches!(
        step,
        UnpairedConnectStep::NeedsDbusConnect {
            pre_pair_paired,
            pair_outcome: PairOutcome {
                just_paired: true,
                resolved_mac: None,
            },
        } if pre_pair_paired == pre_existing
    ));
}

#[test]
fn already_paired_device_skips_pre_direct_snapshot_and_fallback_inspection() {
    let pre_existing = HashSet::from(["AA:BB:CC:DD:EE:FF".to_string()]);
    let mut ops = FakeUnpairedConnectFlowOps {
        cancelled: false,
        snapshot_macs: pre_existing,
        direct_outcome: Ok(DirectConnectOutcome::Skipped),
        fallback_completion: PairCompletion::Pending,
        ensure_paired_outcome: Ok(PairOutcome {
            just_paired: false,
            resolved_mac: None,
        }),
        calls: Vec::new(),
        received_pre_pair: None,
    };

    let step = run_unpaired_connect_step(&mut ops, true, "AA:BB:CC:DD:EE:FF").unwrap();
    assert_eq!(
        ops.calls,
        [
            "try_direct_unpaired_connect",
            "snapshot_paired_macs",
            "ensure_paired",
        ]
    );
    assert!(matches!(
        step,
        UnpairedConnectStep::NeedsDbusConnect {
            pair_outcome: PairOutcome {
                just_paired: false,
                resolved_mac: None,
            },
            ..
        }
    ));
}

#[test]
fn direct_connect_success_skips_pair_inspection_and_ensure_paired() {
    let mut ops = FakeUnpairedConnectFlowOps {
        cancelled: false,
        snapshot_macs: HashSet::new(),
        direct_outcome: Ok(DirectConnectOutcome::Connected),
        fallback_completion: PairCompletion::Pending,
        ensure_paired_outcome: Ok(PairOutcome {
            just_paired: false,
            resolved_mac: None,
        }),
        calls: Vec::new(),
        received_pre_pair: None,
    };

    let step = run_unpaired_connect_step(&mut ops, false, "AA:BB:CC:DD:EE:FF").unwrap();
    assert_eq!(
        ops.calls,
        ["snapshot_paired_macs", "try_direct_unpaired_connect"]
    );
    assert!(matches!(step, UnpairedConnectStep::ConnectedDirectly));
}
