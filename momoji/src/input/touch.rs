use super::{
    RawEvdevEvent, ABS_MT_POSITION_X, ABS_MT_POSITION_Y, ABS_MT_SLOT, ABS_MT_TRACKING_ID, ABS_X,
    ABS_Y, BTN_TOUCH, EV_ABS, EV_KEY, EV_SYN, SYN_REPORT,
};
use std::time::{Duration, Instant};

const TAP_DEBOUNCE: Duration = Duration::from_millis(120);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TouchCalibration {
    pub min_x: i32,
    pub max_x: i32,
    pub min_y: i32,
    pub max_y: i32,
    pub screen_w: u16,
    pub screen_h: u16,
    pub swap_xy: bool,
    pub mirror_x: bool,
    pub mirror_y: bool,
}

impl TouchCalibration {
    pub fn map_to_screen(&self, raw_x: i32, raw_y: i32) -> (u16, u16) {
        let (sx_raw, sx_min, sx_max, sy_raw, sy_min, sy_max) = if self.swap_xy {
            (raw_y, self.min_y, self.max_y, raw_x, self.min_x, self.max_x)
        } else {
            (raw_x, self.min_x, self.max_x, raw_y, self.min_y, self.max_y)
        };

        let mut nx = scale_axis(sx_raw, sx_min, sx_max, self.screen_w);
        let mut ny = scale_axis(sy_raw, sy_min, sy_max, self.screen_h);

        if self.mirror_x {
            nx = self.screen_w.saturating_sub(1).saturating_sub(nx);
        }
        if self.mirror_y {
            ny = self.screen_h.saturating_sub(1).saturating_sub(ny);
        }
        (nx, ny)
    }
}

fn scale_axis(val: i32, min_v: i32, max_v: i32, target_size: u16) -> u16 {
    if target_size <= 1 {
        return 0;
    }
    let span = (max_v - min_v) as i64;
    if span <= 0 {
        return (val.clamp(0, (target_size - 1) as i32)) as u16;
    }
    let clamped = (val.clamp(min_v, max_v) - min_v) as i64;
    let max_out = (target_size - 1) as i64;
    ((clamped * max_out + span / 2) / span).clamp(0, max_out) as u16
}

/// Stateful Linux evdev Multi-Touch (Protocol A & B) tap recognizer.
pub struct TouchStateMachine {
    cal: TouchCalibration,
    active_slot: i32,
    touching: bool,
    has_coords: bool,
    raw_x: i32,
    raw_y: i32,
    saw_release_in_frame: bool,
    last_tap_at: Option<Instant>,
}

impl TouchStateMachine {
    pub fn new(cal: TouchCalibration) -> Self {
        Self {
            cal,
            active_slot: 0,
            touching: false,
            has_coords: false,
            raw_x: 0,
            raw_y: 0,
            saw_release_in_frame: false,
            last_tap_at: None,
        }
    }

    pub fn feed(&mut self, ev: RawEvdevEvent, now: Instant) -> Option<(u16, u16)> {
        match ev.ev_type {
            EV_ABS => match ev.code {
                ABS_MT_SLOT => self.active_slot = ev.value,
                ABS_MT_TRACKING_ID => {
                    if self.active_slot == 0 {
                        if ev.value < 0 {
                            if self.touching {
                                self.touching = false;
                                self.saw_release_in_frame = true;
                            }
                        } else {
                            self.touching = true;
                        }
                    }
                }
                ABS_MT_POSITION_X | ABS_X => {
                    if self.active_slot == 0 {
                        self.raw_x = ev.value;
                        self.has_coords = true;
                        self.touching = true;
                    }
                }
                ABS_MT_POSITION_Y | ABS_Y if self.active_slot == 0 => {
                    self.raw_y = ev.value;
                    self.has_coords = true;
                    self.touching = true;
                }
                _ => {}
            },
            EV_KEY if ev.code == BTN_TOUCH => {
                if ev.value == 1 {
                    self.touching = true;
                } else if ev.value == 0 && self.touching {
                    self.touching = false;
                    self.saw_release_in_frame = true;
                }
            }
            EV_SYN if ev.code == SYN_REPORT && self.saw_release_in_frame && self.has_coords => {
                self.saw_release_in_frame = false;
                let debounced = self
                    .last_tap_at
                    .map(|t| now.duration_since(t) < TAP_DEBOUNCE)
                    .unwrap_or(false);
                let screen = self.cal.map_to_screen(self.raw_x, self.raw_y);
                if crate::sys_util::env_flag_enabled(crate::sys_util::ENV_INPUT_DEBUG) {
                    if debounced {
                        eprintln!(
                            "[touch-input] Tap dropped (debounce) raw=({},{}) -> screen=({},{})",
                            self.raw_x, self.raw_y, screen.0, screen.1
                        );
                    } else {
                        eprintln!(
                            "[touch-input] raw=({},{}) -> screen=({},{})",
                            self.raw_x, self.raw_y, screen.0, screen.1
                        );
                    }
                }
                if !debounced {
                    self.last_tap_at = Some(now);
                    return Some(screen);
                }
            }
            EV_SYN if ev.code == SYN_REPORT && self.saw_release_in_frame && !self.has_coords => {
                self.saw_release_in_frame = false;
                if crate::sys_util::env_flag_enabled(crate::sys_util::ENV_INPUT_DEBUG) {
                    eprintln!("[touch-input] Tap dropped (missing coordinates)");
                }
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_and_scales_touch_coordinates() {
        let swapped_mirrored = TouchCalibration {
            min_x: 0,
            max_x: 1447,
            min_y: 0,
            max_y: 1071,
            screen_w: 1072,
            screen_h: 1448,
            swap_xy: true,
            mirror_x: true,
            mirror_y: false,
        };
        assert_eq!(swapped_mirrored.map_to_screen(0, 0), (1071, 0));
        assert_eq!(swapped_mirrored.map_to_screen(1404, 78), (993, 1404));
    }
}
