//! Target board capability descriptor and concrete board implementations.

pub mod kobo_clara_bw;

pub use kobo_clara_bw::{
    bt_suspend_ack_timeout, bt_suspend_ack_timeout_for, sync_and_log_kernel_timezone,
    KoboRuntimePlatform, KOBO_CAPABILITIES, KOBO_DEFAULT_BASE_DIR, KOBO_RUNTIME_TIMINGS,
};

use crate::kernel::ScreenOrientation;

/// Static hardware capabilities for one target Linux E-Ink board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceCapabilities {
    pub has_bluetooth: bool,
    pub default_orientation: ScreenOrientation,
    pub low_battery_exit_pct: u8,
    pub default_base_dir: &'static str,
}
