//! Target board capability descriptor and concrete board implementations.

pub mod kobo_clara_bw;

pub use kobo_clara_bw::{
    bt_suspend_ack_timeout, bt_suspend_ack_timeout_for, sync_and_log_kernel_timezone,
    KoboRuntimePlatform, KOBO_CAPABILITIES, KOBO_DEFAULT_BASE_DIR, KOBO_RUNTIME_TIMINGS,
};

pub use crate::kernel::DeviceCapabilities;
