use super::super::reconnect::RetrySchedule;
use super::super::{BtCommand, BtEvent};
use super::control::QueuedCommand;
use super::worker::BtWorker;
use std::time::Instant;

impl BtWorker {
    /// Dispatches one queued command; returns `false` only on `BtCommand::Shutdown`.
    pub(super) fn handle_command(&mut self, queued: QueuedCommand) -> bool {
        let cmd_epoch = queued.cmd_epoch;
        match queued.cmd {
            BtCommand::Shutdown => return false,
            BtCommand::Refresh => {
                if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                    return true;
                }
                let snap = self.backend.refresh_status();
                if !self.ctrl.is_superseded(cmd_epoch) {
                    self.publish(snap);
                }
            }
            BtCommand::SetPowered(on) => {
                if !on {
                    self.reconnect.clear_target();
                } else if self.suspended {
                    return true;
                }
                if !self.ctrl.begin_cancellable_op(cmd_epoch) {
                    return true;
                }
                let _ = self.evt_tx.send(BtEvent::Notice(if on {
                    crate::kernel::BtNoticeKind::PoweringOn
                } else {
                    crate::kernel::BtNoticeKind::PoweringOff
                }));
                if let Err(e) = self.backend.set_powered(on) {
                    if !self.ctrl.is_superseded(cmd_epoch) {
                        let _ = self
                            .evt_tx
                            .send(BtEvent::Notice(crate::kernel::BtNoticeKind::BtError(e)));
                    }
                }
                if !self.suspended && !self.ctrl.is_superseded(cmd_epoch) {
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
            }
            BtCommand::ToggleScan => {
                if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                    return true;
                }
                let target = !self.scanning;
                if target {
                    self.scan_started = Some(Instant::now());
                    self.reconnect.clear_timer();
                } else {
                    self.scan_started = None;
                }
                if let Err(e) = self.backend.set_scanning(target) {
                    if !self.ctrl.is_superseded(cmd_epoch) {
                        let _ = self
                            .evt_tx
                            .send(BtEvent::Notice(crate::kernel::BtNoticeKind::ScanFailed(e)));
                    }
                }
                if !self.ctrl.is_superseded(cmd_epoch) {
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
            }
            BtCommand::Connect(mac) => {
                if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                    return true;
                }
                self.reconnect.clear_timer();
                let _ =
                    self.evt_tx
                        .send(BtEvent::Notice(crate::kernel::BtNoticeKind::Connecting {
                            mac: mac.clone(),
                        }));
                // Show the connecting state in the menu immediately so tapping again can cancel.
                let mut pre = self.backend.refresh_status();
                if self.ctrl.is_superseded(cmd_epoch) {
                    return true;
                }
                pre.status = crate::kernel::BtStatusKind::PairingAndConnecting { mac: mac.clone() };
                pre.connecting_mac = Some(mac.clone());
                let _ = self.evt_tx.send(BtEvent::StatusUpdated(pre));
                match self.backend.connect_device(&mac) {
                    Ok(outcome) => {
                        let connected_mac = outcome.mac;
                        let name = outcome.name.unwrap_or_else(|| connected_mac.clone());
                        self.reconnect.evdev_connected = true;
                        if outcome.paired {
                            self.reconnect.want_mac = Some(connected_mac.clone());
                            self.reconnect.want_name = Some(name.clone());
                        }
                        self.reconnect.clear_timer();
                        let _ = self.evt_tx.send(BtEvent::DeviceConnected {
                            mac: connected_mac,
                            name: name.clone(),
                            paired: outcome.paired,
                        });
                        if !self.ctrl.is_superseded(cmd_epoch) {
                            let _ = self.evt_tx.send(BtEvent::Notice(
                                crate::kernel::BtNoticeKind::Connected { name },
                            ));
                        }
                    }
                    Err(e) => {
                        if !self.ctrl.is_superseded(cmd_epoch) {
                            let _ = self.evt_tx.send(BtEvent::Notice(
                                crate::kernel::BtNoticeKind::ConnectFailed(e),
                            ));
                        }
                    }
                }
                if !self.ctrl.is_superseded(cmd_epoch) {
                    let mut snap = self.backend.refresh_status();
                    snap.connecting_mac = None;
                    self.publish(snap);
                }
            }
            BtCommand::CancelOp => {
                self.reconnect.clear_target();
                if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                    return true;
                }
                let _ = self.evt_tx.send(BtEvent::Notice(
                    crate::kernel::BtNoticeKind::ConnectCancelled,
                ));
                let mut snap = self.backend.refresh_status();
                if !self.ctrl.is_superseded(cmd_epoch) {
                    snap.connecting_mac = None;
                    self.publish(snap);
                }
            }
            BtCommand::Disconnect(mac) => {
                // User explicitly disconnected: stop runtime auto-reconnect so we don't fight them.
                self.reconnect.clear_target();
                if !self.ctrl.begin_cancellable_op(cmd_epoch) {
                    return true;
                }
                let _ = self.backend.disconnect_device(&mac);
                if !self.suspended && !self.ctrl.is_superseded(cmd_epoch) {
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
            }
            BtCommand::Remove(mac) => {
                if self
                    .reconnect
                    .want_mac
                    .as_deref()
                    .map(|m| m.eq_ignore_ascii_case(&mac))
                    .unwrap_or(false)
                {
                    self.reconnect.clear_target();
                }
                if self.suspended || !self.ctrl.begin_cancellable_op(cmd_epoch) {
                    return true;
                }
                let _ = self
                    .evt_tx
                    .send(BtEvent::Notice(crate::kernel::BtNoticeKind::Removing {
                        mac: mac.clone(),
                    }));
                match self.backend.remove_device(&mac) {
                    Ok(()) => {
                        if !self.ctrl.is_superseded(cmd_epoch) {
                            let _ = self
                                .evt_tx
                                .send(BtEvent::Notice(crate::kernel::BtNoticeKind::Removed));
                        }
                    }
                    Err(e) => {
                        if !self.ctrl.is_superseded(cmd_epoch) {
                            let _ = self.evt_tx.send(BtEvent::Notice(
                                crate::kernel::BtNoticeKind::RemoveFailed(e),
                            ));
                        }
                    }
                }
                if !self.ctrl.is_superseded(cmd_epoch) {
                    let snap = self.backend.refresh_status();
                    self.publish(snap);
                }
            }
            BtCommand::SetReconnectTarget {
                mac,
                name,
                prefer_live_adoption,
            } => {
                let keep_existing_mac =
                    prefer_live_adoption && mac.is_none() && self.reconnect.want_mac.is_some();
                if keep_existing_mac {
                    if name.is_some() {
                        self.reconnect.want_name = name;
                    }
                } else {
                    self.reconnect.want_mac = mac;
                    self.reconnect.want_name = name;
                }
                self.reconnect.allow_adopt =
                    self.reconnect.want_mac.is_none() && self.reconnect.want_name.is_some();
                self.reconnect.prefer_live_adoption = prefer_live_adoption;
                if self.reconnect.want_mac.is_none() {
                    self.reconnect.clear_timer();
                }
            }
            BtCommand::NotifyEvdevState { connected } => {
                let was_connected = self.reconnect.evdev_connected;
                self.reconnect.evdev_connected = connected;
                if connected || self.suspended || self.ctrl.is_superseded(cmd_epoch) {
                    if connected && self.reconnect.next_retry_at.is_some() {
                        eprintln!(
                            "[bt-retry] Evdev keyboard became active; cancelling pending host retry"
                        );
                    }
                    self.reconnect.clear_timer();
                } else if was_connected && !self.scanning {
                    if let Some(mac) = self.reconnect.want_mac.clone() {
                        self.backend.ensure_discoverable_for_reconnect();
                        self.reconnect.begin_schedule(RetrySchedule::Disconnect);
                        if let Some(delay) = self.reconnect.schedule_next(Instant::now()) {
                            eprintln!(
                                "[bt-retry] Keyboard disconnected; waiting {}s before host reconnect ({})",
                                delay.as_secs(),
                                mac
                            );
                        }
                    }
                }
            }
            BtCommand::AutoReconnect { mac, fallback_name } => {
                if self.suspended {
                    return true;
                }
                self.reconnect.want_mac = Some(mac.clone());
                self.reconnect.want_name = fallback_name.clone();
                self.reconnect.begin_schedule(RetrySchedule::Wake);
                self.run_auto_reconnect(cmd_epoch, &mac, fallback_name.as_deref());
            }
            BtCommand::PrepareSuspend {
                sleep_epoch,
                deadline,
                ack_tx,
            } => {
                // Keep want_mac across suspend, only pause timers & stop discovery.
                self.prepare_suspend(cmd_epoch, sleep_epoch, deadline, ack_tx);
            }
            BtCommand::OnWake {
                sleep_epoch,
                evdev_connected,
            } => {
                self.on_wake(cmd_epoch, sleep_epoch, evdev_connected);
            }
        }
        true
    }
}
