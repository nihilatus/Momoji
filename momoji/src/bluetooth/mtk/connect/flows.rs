use super::super::dbus_cli::{dbus_call_cancellable, DbusError};
use super::super::diag::{log_device_props, log_input_devices};
use super::super::pairing::{DirectConnectOutcome, PairCompletion, PairOutcome};
use super::super::parser::DeviceConnectInfo;
use super::super::{MtkBluedroidBackend, POST_DISCONNECT_SETTLE};
use super::ConnectError;
use std::collections::HashSet;
use std::thread;
use std::time::{Duration, Instant};

pub(super) trait PostPairAclRetryOps {
    fn is_cancelled(&mut self) -> bool;
    fn disconnect(&mut self);
    fn wait_disconnected(&mut self) -> bool;
    fn settle_after_disconnect(&mut self);
    fn reconnect(&mut self) -> Result<(), ConnectError>;
    fn wait_for_hid(&mut self) -> bool;
}

pub(super) fn should_attempt_post_pair_acl_retry(
    just_paired: bool,
    kbd_ready: bool,
    has_uhid_keyboard: bool,
) -> bool {
    just_paired && !kbd_ready && !has_uhid_keyboard
}

pub(super) fn run_post_pair_acl_retry_once<O: PostPairAclRetryOps>(
    ops: &mut O,
    just_paired: bool,
    kbd_ready: bool,
    has_uhid_keyboard: bool,
) -> Result<bool, ConnectError> {
    if !should_attempt_post_pair_acl_retry(just_paired, kbd_ready, has_uhid_keyboard) {
        return Ok(kbd_ready);
    }
    if ops.is_cancelled() {
        return Err(ConnectError::Cancelled);
    }

    ops.disconnect();
    if ops.is_cancelled() {
        return Err(ConnectError::Cancelled);
    }
    if !ops.wait_disconnected() {
        return if ops.is_cancelled() {
            Err(ConnectError::Cancelled)
        } else {
            Err(ConnectError::HidNotEstablished)
        };
    }
    if ops.is_cancelled() {
        return Err(ConnectError::Cancelled);
    }

    ops.settle_after_disconnect();
    if ops.is_cancelled() {
        return Err(ConnectError::Cancelled);
    }

    ops.reconnect()?;
    if ops.is_cancelled() {
        return Err(ConnectError::Cancelled);
    }
    let kbd_ready = ops.wait_for_hid();
    if ops.is_cancelled() {
        return Err(ConnectError::Cancelled);
    }
    if kbd_ready {
        Ok(true)
    } else {
        Err(ConnectError::HidNotEstablished)
    }
}

pub(super) struct MtkPostPairAclRetry<'a> {
    pub(super) backend: &'a mut MtkBluedroidBackend,
    pub(super) target_mac: &'a str,
    pub(super) target_path: &'a str,
    pub(super) connect_timeout_ms: u32,
}

impl PostPairAclRetryOps for MtkPostPairAclRetry<'_> {
    fn is_cancelled(&mut self) -> bool {
        self.backend.is_cancelled()
    }

    fn disconnect(&mut self) {
        eprintln!(
            "[bt-mtk] Post-pair link for {} had no HID keyboard; recycling ACL and retrying Connect once",
            self.target_mac
        );
        let connected = if self.backend.is_cancelled() {
            false
        } else {
            let deadline = Instant::now() + Duration::from_secs(1);
            match self.backend.dbus_call_bounded(
                self.target_path,
                "org.freedesktop.DBus.Properties.Get",
                &["string:org.bluez.Device1", "string:Connected"],
                1_000,
                Some(deadline),
            ) {
                Ok(out) => out.contains("boolean true"),
                Err(DbusError::UnknownObject(_)) | Err(DbusError::Cancelled) => false,
                Err(e) => {
                    eprintln!(
                        "[bt-mtk] Post-pair Connected check for {} failed: {}; leaving ACL unchanged",
                        self.target_mac, e
                    );
                    false
                }
            }
        };
        if connected {
            let disconnect = dbus_call_cancellable(
                self.target_path,
                "org.bluez.Device1.Disconnect",
                &[],
                2_000,
                self.backend.cancel.as_deref(),
            );
            if let Err(e) = disconnect {
                eprintln!(
                    "[bt-mtk] Post-pair Disconnect({}) before retry failed: {}",
                    self.target_mac, e
                );
            }
        }
    }

    fn wait_disconnected(&mut self) -> bool {
        // [DEFAULT] Three seconds allows the transient post-pair ACL to drop without
        // stalling cancellation; the wait itself polls every 250 ms.
        let disconnected = self
            .backend
            .wait_device_disconnected(self.target_path, Duration::from_secs(3));
        if !disconnected && !self.backend.is_cancelled() {
            eprintln!(
                "[bt-mtk] WARNING: Post-pair link for {} stayed Connected after Disconnect; skipping Connect retry",
                self.target_mac
            );
        }
        disconnected
    }

    fn settle_after_disconnect(&mut self) {
        let step = Duration::from_millis(200);
        let deadline = Instant::now() + POST_DISCONNECT_SETTLE;
        while Instant::now() < deadline && !self.backend.is_cancelled() {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            thread::sleep(step.min(remaining));
        }
    }

    fn reconnect(&mut self) -> Result<(), ConnectError> {
        let _ = log_device_props("pre-connect-retry", self.target_path);
        self.backend.establish_dbus_connection(
            self.target_mac,
            self.target_path,
            self.connect_timeout_ms,
        )?;
        let _ = log_device_props("post-connect-retry", self.target_path);
        log_input_devices("post-connect-retry", self.backend.hid_probe.as_ref());
        Ok(())
    }

    fn wait_for_hid(&mut self) -> bool {
        self.backend
            .wait_for_live_hid_keyboard_for(self.target_mac, Duration::from_secs(4))
    }
}

pub(super) trait UnpairedConnectFlowOps {
    fn is_cancelled(&mut self) -> bool;
    fn snapshot_paired_macs(&mut self) -> HashSet<String>;
    fn try_direct_unpaired_connect(&mut self) -> Result<DirectConnectOutcome, ConnectError>;
    fn inspect_pair_completion(&mut self, pre_pair_paired: &HashSet<String>) -> PairCompletion;
    fn clear_pairing_prompt(&mut self);
    fn ensure_paired(
        &mut self,
        pre_pair_paired: &HashSet<String>,
    ) -> Result<PairOutcome, ConnectError>;
}

pub(super) enum UnpairedConnectStep {
    ConnectedDirectly,
    NeedsDbusConnect {
        pre_pair_paired: HashSet<String>,
        pair_outcome: PairOutcome,
    },
}

pub(super) fn run_unpaired_connect_step<O: UnpairedConnectFlowOps>(
    ops: &mut O,
    initially_paired: bool,
    mac: &str,
) -> Result<UnpairedConnectStep, ConnectError> {
    let pre_pair_paired = (!initially_paired).then(|| ops.snapshot_paired_macs());
    let direct_outcome = ops.try_direct_unpaired_connect()?;
    if ops.is_cancelled() {
        return Err(ConnectError::Cancelled);
    }
    match direct_outcome {
        DirectConnectOutcome::Connected => Ok(UnpairedConnectStep::ConnectedDirectly),
        DirectConnectOutcome::FallBackToPair => {
            let pre_pair_paired = pre_pair_paired.unwrap_or_else(|| ops.snapshot_paired_macs());
            match ops.inspect_pair_completion(&pre_pair_paired) {
                PairCompletion::Resolved(resolved_mac) => {
                    eprintln!(
                        "[bt-mtk] Direct connect already resolved BLE RPA bond: {} -> {}; skipping redundant Pair()",
                        mac, resolved_mac
                    );
                    ops.clear_pairing_prompt();
                    Ok(UnpairedConnectStep::NeedsDbusConnect {
                        pre_pair_paired,
                        pair_outcome: PairOutcome {
                            just_paired: true,
                            resolved_mac: Some(resolved_mac),
                        },
                    })
                }
                PairCompletion::OriginalDevice => {
                    eprintln!(
                        "[bt-mtk] Direct connect already paired {}; skipping redundant Pair()",
                        mac
                    );
                    ops.clear_pairing_prompt();
                    Ok(UnpairedConnectStep::NeedsDbusConnect {
                        pre_pair_paired,
                        pair_outcome: PairOutcome {
                            just_paired: true,
                            resolved_mac: None,
                        },
                    })
                }
                PairCompletion::Pending => {
                    let pair_outcome = ops.ensure_paired(&pre_pair_paired)?;
                    Ok(UnpairedConnectStep::NeedsDbusConnect {
                        pre_pair_paired,
                        pair_outcome,
                    })
                }
            }
        }
        DirectConnectOutcome::Skipped => {
            let pre_pair_paired = pre_pair_paired.unwrap_or_else(|| ops.snapshot_paired_macs());
            let pair_outcome = ops.ensure_paired(&pre_pair_paired)?;
            Ok(UnpairedConnectStep::NeedsDbusConnect {
                pre_pair_paired,
                pair_outcome,
            })
        }
    }
}

pub(super) struct MtkUnpairedConnectFlow<'a> {
    pub(super) backend: &'a mut MtkBluedroidBackend,
    pub(super) mac: &'a str,
    pub(super) dev_path: &'a str,
    pub(super) connect_info: &'a DeviceConnectInfo,
    pub(super) ble_connect_timeout_ms: u32,
}

impl UnpairedConnectFlowOps for MtkUnpairedConnectFlow<'_> {
    fn is_cancelled(&mut self) -> bool {
        self.backend.is_cancelled()
    }

    fn snapshot_paired_macs(&mut self) -> HashSet<String> {
        self.backend.snapshot_paired_macs()
    }

    fn try_direct_unpaired_connect(&mut self) -> Result<DirectConnectOutcome, ConnectError> {
        self.backend.try_direct_unpaired_connect(
            self.mac,
            self.dev_path,
            self.connect_info,
            self.ble_connect_timeout_ms,
        )
    }

    fn inspect_pair_completion(&mut self, pre_pair_paired: &HashSet<String>) -> PairCompletion {
        self.backend
            .inspect_pair_completion(self.mac, pre_pair_paired)
    }

    fn clear_pairing_prompt(&mut self) {
        self.backend.clear_pairing_prompt();
    }

    fn ensure_paired(
        &mut self,
        pre_pair_paired: &HashSet<String>,
    ) -> Result<PairOutcome, ConnectError> {
        self.backend
            .ensure_paired(self.mac, self.dev_path, pre_pair_paired)
    }
}
