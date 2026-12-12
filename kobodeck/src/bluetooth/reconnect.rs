use crate::ui::BtDeviceRow;
use std::time::{Duration, Instant};

/// Backoff schedule (seconds) for host-initiated BLE/BT reconnect after a keyboard disconnects
/// or fails to reconnect. Starts with 5s to give the keyboard / Bluedroid time to reconnect first.
const RECONNECT_BACKOFF_SECS: &[u64] = &[5, 10, 20, 30, 60];

#[derive(Debug, Default)]
pub(super) struct ReconnectState {
    /// Runtime desired reconnect target (cleared by manual Disconnect, SetPowered(false),
    /// Remove, CancelOp, or BondInvalid; preserved across transient keyboard power-cycles).
    pub(super) want_mac: Option<String>,
    pub(super) want_name: Option<String>,
    /// Allows adopting a single paired+connected device from Refresh when kobodeck took over
    /// an already-connected Nickel keyboard with `bt_auto_connect=true` and no saved MAC yet.
    pub(super) allow_adopt: bool,
    pub(super) evdev_connected: bool,
    pub(super) retry_step: usize,
    pub(super) next_retry_at: Option<Instant>,
}

impl ReconnectState {
    fn backoff_for_step(step: usize) -> Duration {
        let idx = step.min(RECONNECT_BACKOFF_SECS.len() - 1);
        Duration::from_secs(RECONNECT_BACKOFF_SECS[idx])
    }

    pub(super) fn schedule_next(&mut self, now: Instant) -> Option<Duration> {
        if self.want_mac.is_none() || self.evdev_connected {
            self.next_retry_at = None;
            return None;
        }
        let delay = Self::backoff_for_step(self.retry_step);
        self.next_retry_at = Some(now + delay);
        self.retry_step = (self.retry_step + 1).min(RECONNECT_BACKOFF_SECS.len() - 1);
        Some(delay)
    }

    pub(super) fn schedule_after(&mut self, now: Instant, delay: Duration) {
        if self.want_mac.is_none() || self.evdev_connected {
            self.next_retry_at = None;
            return;
        }
        self.next_retry_at = Some(now + delay);
        self.retry_step = 0;
    }

    pub(super) fn clear_timer(&mut self) {
        self.next_retry_at = None;
        self.retry_step = 0;
    }

    pub(super) fn clear_target(&mut self) {
        self.want_mac = None;
        self.want_name = None;
        self.allow_adopt = false;
        self.clear_timer();
    }

    pub(super) fn adopt_connected_device_if_missing(&mut self, devices: &[BtDeviceRow]) {
        if !self.allow_adopt || self.want_mac.is_some() || !self.evdev_connected {
            return;
        }
        let wanted = self.want_name.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let matched = wanted
            .and_then(|name| {
                devices
                    .iter()
                    .find(|d| d.paired && d.connected && d.name.trim().eq_ignore_ascii_case(name))
            })
            .or_else(|| {
                let connected_paired_hid: Vec<&BtDeviceRow> = devices
                    .iter()
                    .filter(|d| d.paired && d.connected && d.is_hid)
                    .collect();
                if connected_paired_hid.len() == 1 {
                    Some(connected_paired_hid[0])
                } else {
                    None
                }
            });
        if let Some(dev) = matched {
            eprintln!(
                "[bt-retry] Adopted active paired keyboard \"{}\" ({}) as runtime reconnect target",
                dev.name, dev.mac
            );
            self.want_mac = Some(dev.mac.clone());
            self.want_name = Some(dev.name.clone());
            self.allow_adopt = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_schedule_progresses_and_caps_at_60s() {
        let mut st = ReconnectState {
            want_mac: Some("AA:BB:CC:DD:EE:FF".into()),
            want_name: Some("KoboDeck JIS KB".into()),
            allow_adopt: false,
            evdev_connected: false,
            retry_step: 0,
            next_retry_at: None,
        };
        let now = Instant::now();
        let expected = [5u64, 10, 20, 30, 60, 60];
        for secs in expected {
            assert_eq!(st.schedule_next(now), Some(Duration::from_secs(secs)));
        }
        // Clearing timer resets backoff step back to 5s
        st.clear_timer();
        assert_eq!(st.schedule_next(now), Some(Duration::from_secs(5)));
        // When evdev is connected, scheduling produces None
        st.evdev_connected = true;
        assert_eq!(st.schedule_next(now), None);
    }

    #[test]
    fn manual_disconnect_and_power_off_clear_runtime_reconnect_target() {
        let mut st = ReconnectState {
            want_mac: Some("AA:BB:CC:DD:EE:FF".into()),
            want_name: Some("KoboDeck JIS KB".into()),
            allow_adopt: false,
            evdev_connected: true,
            retry_step: 2,
            next_retry_at: Some(Instant::now() + Duration::from_secs(20)),
        };
        st.clear_target();
        assert!(st.want_mac.is_none());
        assert!(st.want_name.is_none());
        assert!(!st.allow_adopt);
        assert!(st.next_retry_at.is_none());
        assert_eq!(st.retry_step, 0);
        // Even after evdev disconnects, no retry is scheduled when want_mac is cleared
        st.evdev_connected = false;
        assert_eq!(st.schedule_next(Instant::now()), None);
    }
}
