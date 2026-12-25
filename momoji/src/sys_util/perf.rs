use super::env::{env_flag_enabled, ENV_PERF_DEBUG};
use std::fmt;
use std::sync::OnceLock;
use std::time::Duration;

pub fn perf_debug_enabled() -> bool {
    static PERF_DEBUG: OnceLock<bool> = OnceLock::new();
    *PERF_DEBUG.get_or_init(|| env_flag_enabled(ENV_PERF_DEBUG))
}

pub struct PerfMs(pub Duration);

impl fmt::Display for PerfMs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let us = self.0.as_micros();
        write!(f, "{}.{:03}ms", us / 1000, us % 1000)
    }
}

pub fn perf_us_display(us: u64) -> PerfMs {
    PerfMs(Duration::from_micros(us))
}

pub fn duration_us(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}
