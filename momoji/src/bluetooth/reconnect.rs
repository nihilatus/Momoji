use super::keyboard_match::has_keyboard_for_device;
use crate::kernel::BtDeviceRow;
use crate::kernel::SysfsKeyboardNode;
use std::time::{Duration, Instant};

const WAKE_RECONNECT_SECS: &[u64] = &[2, 6];
const DISCONNECT_RECONNECT_SECS: &[u64] = &[5];

#[derive(Debug, Clone, Copy, Default)]
pub(super) enum RetrySchedule {
    #[default]
    Wake,
    Disconnect,
}

#[derive(Debug, Default)]
pub(super) struct ReconnectState {
    /// Runtime desired reconnect target (cleared by manual Disconnect, SetPowered(false),
    /// Remove, CancelOp, or BondInvalid; preserved across transient keyboard power-cycles).
    pub(super) want_mac: Option<String>,
    pub(super) want_name: Option<String>,
    /// Allows adopting a paired+connected device when there is no saved reconnect target.
    pub(super) allow_adopt: bool,
    /// On startup takeover, a live device must override a potentially stale saved target.
    pub(super) prefer_live_adoption: bool,
    pub(super) evdev_connected: bool,
    pub(super) retry_step: usize,
    pub(super) retry_schedule: RetrySchedule,
    pub(super) next_retry_at: Option<Instant>,
}

impl ReconnectState {
    fn delays(&self) -> &'static [u64] {
        match self.retry_schedule {
            RetrySchedule::Wake => WAKE_RECONNECT_SECS,
            RetrySchedule::Disconnect => DISCONNECT_RECONNECT_SECS,
        }
    }

    pub(super) fn begin_schedule(&mut self, schedule: RetrySchedule) {
        self.retry_schedule = schedule;
        self.retry_step = 0;
        self.next_retry_at = None;
    }

    pub(super) fn schedule_next(&mut self, now: Instant) -> Option<Duration> {
        if self.want_mac.is_none() || self.evdev_connected {
            self.next_retry_at = None;
            return None;
        }
        let Some(secs) = self.delays().get(self.retry_step).copied() else {
            self.next_retry_at = None;
            eprintln!("[bt-retry] Exhausted host reconnect attempts; entering passive standby");
            return None;
        };
        let delay = Duration::from_secs(secs);
        self.next_retry_at = Some(now + delay);
        self.retry_step += 1;
        Some(delay)
    }

    pub(super) fn clear_timer(&mut self) {
        self.next_retry_at = None;
        self.retry_step = 0;
    }

    pub(super) fn clear_target(&mut self) {
        self.want_mac = None;
        self.want_name = None;
        self.allow_adopt = false;
        self.prefer_live_adoption = false;
        self.clear_timer();
    }

    fn live_keyboard_candidate<'a>(
        &self,
        devices: &'a [BtDeviceRow],
        keyboard_nodes: &[SysfsKeyboardNode],
    ) -> Option<&'a BtDeviceRow> {
        let connected_devices = devices
            .iter()
            .filter(|device| device.connected)
            .map(|device| (device.mac.clone(), device.name.clone()))
            .collect::<Vec<_>>();
        let candidates: Vec<&BtDeviceRow> = devices
            .iter()
            .filter(|d| d.paired && d.connected)
            .filter(|d| has_keyboard_for_device(&d.mac, &connected_devices, keyboard_nodes))
            .collect();
        let wanted = self
            .want_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        wanted
            .and_then(|name| {
                candidates
                    .iter()
                    .copied()
                    .find(|d| d.name.trim().eq_ignore_ascii_case(name))
            })
            .or_else(|| {
                if candidates.len() == 1 {
                    Some(candidates[0])
                } else {
                    None
                }
            })
    }

    pub(super) fn adopt_connected_device(
        &mut self,
        devices: &[BtDeviceRow],
        keyboard_nodes: &[SysfsKeyboardNode],
    ) -> Option<BtDeviceRow> {
        if self.prefer_live_adoption && self.evdev_connected {
            if let Some(dev) = self.live_keyboard_candidate(devices, keyboard_nodes) {
                let changed_mac = self
                    .want_mac
                    .as_deref()
                    .map(|mac| !mac.eq_ignore_ascii_case(&dev.mac))
                    .unwrap_or(true);
                self.want_mac = Some(dev.mac.clone());
                self.want_name = Some(dev.name.clone());
                self.prefer_live_adoption = false;
                self.allow_adopt = false;
                if changed_mac {
                    eprintln!(
                        "[bt-retry] Adopted live keyboard \"{}\" ({}) over saved reconnect target",
                        dev.name, dev.mac
                    );
                    return Some(dev.clone());
                }
            }
        } else if self.allow_adopt && self.want_mac.is_none() && self.evdev_connected {
            if let Some(dev) = self.live_keyboard_candidate(devices, keyboard_nodes) {
                eprintln!(
                    "[bt-retry] Adopted active paired keyboard \"{}\" ({}) as runtime reconnect target",
                    dev.name, dev.mac
                );
                self.want_mac = Some(dev.mac.clone());
                self.want_name = Some(dev.name.clone());
                self.allow_adopt = false;
            }
        }
        None
    }
}

#[cfg(test)]
mod tests;
