use crate::kernel::ScreenOrientation;

/// Static hardware capabilities for one target Linux E-Ink board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeviceCapabilities {
    pub device_name: &'static str,
    pub has_bluetooth: bool,
    pub default_orientation: ScreenOrientation,
    pub low_battery_exit_pct: u8,
    pub default_base_dir: &'static str,
}
