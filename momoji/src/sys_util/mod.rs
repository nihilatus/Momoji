//! - **Layer**: Layer 1（無狀態系統基礎設施）
//! - **唯一職責**: 提供 FAT32 原子寫入／目錄同步、`ENV_*` 註冊表、LRU 快取、唯讀 `ByteBacking` mmap 與時間／效能格式工具。
//! - **禁止事項**: 禁止領域策略、UI 文案、跨層依賴與可變全域狀態（僅允許唯讀 `OnceLock<T>`）。
//! - **擴充接縫**: 新增 `MOMOJI_*` 環境變數須同步登記於 `env.rs` 與 `docs/environment.md`。

mod atomic;
mod env;
mod lru;
mod mmap;
mod perf;
mod time;

pub use atomic::{
    append_path_suffix, parent_dir_or_current, sync_dir, write_atomic_bytes, write_atomic_with,
};
#[cfg(test)]
pub(crate) use env::real_assets_required_for_tests;
pub use env::{
    env_bool, env_bool_checked, env_bool_or, env_flag_enabled, parse_bool_str,
    ENV_BRIGHTNESS_INVERTED, ENV_BRIGHTNESS_MAX, ENV_BRIGHTNESS_PATH, ENV_BT_DEBUG,
    ENV_BT_POWER_OFF_ON_SUSPEND, ENV_HOME, ENV_INPUT_DEBUG, ENV_MANAGED_LAUNCHER, ENV_PERF_DEBUG,
    ENV_REQUIRE_REAL_ASSETS, ENV_TOUCH_DEV, ENV_TOUCH_MIRROR_X, ENV_TOUCH_MIRROR_Y,
    ENV_TOUCH_SWAP_XY, ENV_VAR_REGISTRY, ENV_WARMTH_INVERTED, ENV_WARMTH_MAX, ENV_WARMTH_PATH,
};
#[cfg(test)]
use env::{parse_env_bool_value, real_assets_required_from_value};
pub(crate) use lru::LruCache;
#[cfg(test)]
pub(crate) use mmap::validate_mmap_len;
pub use mmap::ByteBacking;
pub use perf::{duration_us, perf_debug_enabled, perf_us_display, PerfMs};
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::io::{self, Write};
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::time::Duration;
#[cfg(test)]
use time::{
    days_from_civil, describe_etc_localtime, epoch_from_wall, libc_offset_secs_to_minutes_west,
    sync_kernel_timezone_with, system_epoch_secs_nanos, KernelTimezone,
};
pub use time::{
    diagnose_time_layout, sync_kernel_timezone_to_localtime, time_layout_snapshot,
    KernelTzSyncOutcome, TimeLayoutDiagnosis, TimeLayoutSnapshot, TimeWallClock,
};

/// Unicode Variation Selector (SVS / IVS) predicate, shared by the
/// writer grapheme rules and the render font engine so the two
/// definitions can never drift apart.
pub fn is_variation_selector(ch: char) -> bool {
    let cp = ch as u32;
    (0xFE00..=0xFE0F).contains(&cp) || (0xE0100..=0xE01EF).contains(&cp)
}

#[cfg(test)]
mod tests;
