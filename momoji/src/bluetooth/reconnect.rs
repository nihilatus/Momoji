use crate::ui::BtDeviceRow;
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

    fn live_hid_candidate<'a>(&self, devices: &'a [BtDeviceRow]) -> Option<&'a BtDeviceRow> {
        let candidates: Vec<&BtDeviceRow> = devices
            .iter()
            .filter(|d| d.paired && d.connected && d.is_hid)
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
    ) -> Option<BtDeviceRow> {
        if self.prefer_live_adoption && self.evdev_connected {
            if let Some(dev) = self.live_hid_candidate(devices) {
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
            if let Some(dev) = self.live_hid_candidate(devices) {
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
mod tests {
    use super::*;

    fn target_state(schedule: RetrySchedule) -> ReconnectState {
        ReconnectState {
            want_mac: Some("AA:BB:CC:DD:EE:FF".into()),
            want_name: Some("Momoji JIS KB".into()),
            retry_schedule: schedule,
            ..ReconnectState::default()
        }
    }

    #[test]
    fn wake_schedule_has_two_finite_retries() {
        let mut st = target_state(RetrySchedule::Wake);
        let now = Instant::now();
        assert_eq!(st.schedule_next(now), Some(Duration::from_secs(2)));
        assert_eq!(st.schedule_next(now), Some(Duration::from_secs(6)));
        assert_eq!(st.schedule_next(now), None);
        assert!(st.next_retry_at.is_none());
        assert_eq!(st.retry_step, 2);
    }

    #[test]
    fn unexpected_disconnect_schedule_has_one_finite_retry() {
        let mut st = target_state(RetrySchedule::Disconnect);
        let now = Instant::now();
        assert_eq!(st.schedule_next(now), Some(Duration::from_secs(5)));
        assert_eq!(st.schedule_next(now), None);
        assert!(st.next_retry_at.is_none());
        assert_eq!(st.retry_step, 1);
    }

    #[test]
    fn live_hid_adoption_overrides_a_stale_saved_mac() {
        let mut st = target_state(RetrySchedule::Wake);
        st.prefer_live_adoption = true;
        st.evdev_connected = true;
        let live = BtDeviceRow {
            mac: "11:22:33:44:55:66".into(),
            name: "Current Keyboard".into(),
            paired: true,
            connected: true,
            is_hid: true,
        };
        let adopted = st.adopt_connected_device(&[live.clone()]);

        assert_eq!(adopted, Some(live));
        assert_eq!(st.want_mac.as_deref(), Some("11:22:33:44:55:66"));
        assert_eq!(st.want_name.as_deref(), Some("Current Keyboard"));
        assert!(!st.prefer_live_adoption);
    }

    #[test]
    fn adoption_requires_a_unique_live_paired_hid_if_name_does_not_match() {
        let mut st = target_state(RetrySchedule::Wake);
        st.prefer_live_adoption = true;
        st.evdev_connected = true;
        let devices = ["11:22:33:44:55:66", "22:33:44:55:66:77"]
            .iter()
            .map(|mac| BtDeviceRow {
                mac: (*mac).into(),
                name: "Other Keyboard".into(),
                paired: true,
                connected: true,
                is_hid: true,
            })
            .collect::<Vec<_>>();

        assert!(st.adopt_connected_device(&devices).is_none());
        assert_eq!(st.want_mac.as_deref(), Some("AA:BB:CC:DD:EE:FF"));
        assert!(st.prefer_live_adoption);
    }

    #[test]
    fn clearing_target_stops_future_retries() {
        let mut st = target_state(RetrySchedule::Wake);
        st.clear_target();
        assert!(st.want_mac.is_none());
        assert!(st.want_name.is_none());
        assert!(!st.allow_adopt);
        assert!(!st.prefer_live_adoption);
        assert!(st.next_retry_at.is_none());
        assert_eq!(st.retry_step, 0);
        assert_eq!(st.schedule_next(Instant::now()), None);
    }
}
