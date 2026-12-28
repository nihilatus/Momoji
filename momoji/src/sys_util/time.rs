use std::env;
use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// Broken-down wall-clock fields from `libc::localtime_r` (diagnostic only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeWallClock {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// Read-only snapshot of the three clock layers that decide how an epoch
/// instant is rendered as wall time on device: the kernel `CLOCK_REALTIME`
/// epoch, the libc local-time offset (from `TZ` / `/etc/localtime`), and the
/// kernel timezone offset used by the FAT driver. Used only by
/// `--probe-hw`; never consulted on the normal run path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeLayoutSnapshot {
    pub epoch_secs: i64,
    pub epoch_nanos: u32,
    pub libc_offset_secs: Option<i64>,
    pub libc_wall: Option<TimeWallClock>,
    pub kernel_tz_minuteswest: Option<i64>,
    pub tz_env: Option<String>,
    pub etc_localtime_exists: bool,
    pub etc_localtime: String,
}

impl TimeLayoutSnapshot {
    /// Kernel timezone expressed as an offset east of UTC, in seconds
    /// (the kernel stores `tz_minuteswest`, minutes *west* of UTC).
    pub fn kernel_offset_secs(&self) -> Option<i64> {
        self.kernel_tz_minuteswest
            .map(|minutes_west| minutes_west.saturating_mul(-60))
    }

    pub fn diagnosis(&self) -> TimeLayoutDiagnosis {
        diagnose_time_layout(
            self.libc_offset_secs,
            self.kernel_tz_minuteswest,
            self.etc_localtime_exists,
        )
    }
}

/// Classification of how the libc and kernel timezone layers line up.
/// `as_str` values are stable tokens for `--probe-hw` log parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeLayoutDiagnosis {
    Consistent,
    LibcOffsetZeroSuspect,
    KernelTzMismatch,
    LibcUnavailable,
    KernelTzUnavailable,
}

impl TimeLayoutDiagnosis {
    pub fn as_str(self) -> &'static str {
        match self {
            TimeLayoutDiagnosis::Consistent => "consistent",
            TimeLayoutDiagnosis::LibcOffsetZeroSuspect => "libc_offset_zero_suspect",
            TimeLayoutDiagnosis::KernelTzMismatch => "kernel_tz_mismatch",
            TimeLayoutDiagnosis::LibcUnavailable => "libc_unavailable",
            TimeLayoutDiagnosis::KernelTzUnavailable => "kernel_tz_unavailable",
        }
    }
}

/// Pure classification of the libc vs kernel timezone offsets. A zero libc
/// offset while `/etc/localtime` exists is suspect (the zone file was not
/// picked up), even if the kernel offset happens to also be zero.
pub fn diagnose_time_layout(
    libc_offset_secs: Option<i64>,
    kernel_tz_minuteswest: Option<i64>,
    etc_localtime_exists: bool,
) -> TimeLayoutDiagnosis {
    let Some(libc_offset_secs) = libc_offset_secs else {
        return TimeLayoutDiagnosis::LibcUnavailable;
    };
    let Some(kernel_tz_minuteswest) = kernel_tz_minuteswest else {
        return TimeLayoutDiagnosis::KernelTzUnavailable;
    };
    if libc_offset_secs == 0 && etc_localtime_exists {
        return TimeLayoutDiagnosis::LibcOffsetZeroSuspect;
    }
    let kernel_offset_secs = kernel_tz_minuteswest.saturating_mul(-60);
    if libc_offset_secs == kernel_offset_secs {
        TimeLayoutDiagnosis::Consistent
    } else {
        TimeLayoutDiagnosis::KernelTzMismatch
    }
}

pub(super) fn system_epoch_secs_nanos(now: SystemTime) -> (i64, u32) {
    match now.duration_since(UNIX_EPOCH) {
        Ok(duration) => (
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX),
            duration.subsec_nanos(),
        ),
        Err(error) => {
            let duration = error.duration();
            let secs = i64::try_from(duration.as_secs()).unwrap_or(i64::MAX);
            if duration.subsec_nanos() == 0 {
                (secs.saturating_neg(), 0)
            } else {
                (
                    secs.saturating_neg().saturating_sub(1),
                    1_000_000_000 - duration.subsec_nanos(),
                )
            }
        }
    }
}

pub(super) fn describe_etc_localtime(path: &Path) -> (bool, String) {
    match fs::symlink_metadata(path) {
        Err(_) => (false, "missing".to_string()),
        Ok(metadata) if metadata.file_type().is_symlink() => match fs::read_link(path) {
            Ok(target) => (true, format!("symlink->{}", target.display())),
            Err(_) => (true, "symlink".to_string()),
        },
        Ok(metadata) => (true, format!("file size={}", metadata.len())),
    }
}

/// Days-from-civil (Howard Hinnant's algorithm, proleptic Gregorian):
/// days between 1970-01-01 and `year-month-day`.
pub(super) fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year_adj = if month <= 2 { year - 1 } else { year };
    let era = if year_adj >= 0 {
        year_adj
    } else {
        year_adj - 399
    } / 400;
    let yoe = year_adj - era * 400;
    let mp = ((month + 9) % 12) as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Seconds from the Unix epoch treating a wall clock as if it were UTC.
pub(super) fn epoch_from_wall(wall: &TimeWallClock) -> i64 {
    days_from_civil(i64::from(wall.year), wall.month, wall.day) * 86_400
        + i64::from(wall.hour) * 3_600
        + i64::from(wall.minute) * 60
        + i64::from(wall.second)
}

// Declared directly instead of via `libc::localtime_r`: the `libc` crate's
// `time_t` alias has no usable spelling on 32-bit musl targets without the
// unstable time64 cfg, while both supported targets (x86_64 gnu and armv7
// musl under current rustc) use a 64-bit `time_t` at the ABI level.
extern "C" {
    fn localtime_r(timep: *const i64, result: *mut u8) -> *mut u8;
}

/// `localtime_r` offset + wall clock for `epoch_secs` (this is
/// the same conversion the C library applies to `TZ` / `/etc/localtime`).
/// Only the leading `int` fields of `struct tm` (identical layout in glibc
/// and musl) are read; the offset is derived by treating the wall clock as
/// UTC, which avoids the layout-divergent `tm_gmtoff` tail field. Returns
/// `None` when conversion fails.
fn libc_local_offset(epoch_secs: i64) -> Option<(i64, TimeWallClock)> {
    #[repr(C, align(8))]
    struct TmStorage([u8; 128]);
    const _: () = assert!(std::mem::align_of::<TmStorage>() >= 8);
    const _: () = assert!(std::mem::size_of::<TmStorage>() >= 128);

    // SAFETY: `epoch_secs` lives through the call. `TmStorage` is 8-byte
    // aligned (`repr(C, align(8))`, verified by the const assertions above),
    // covering the `struct tm` alignment contract on ARMv7 musl (4 bytes) and
    // x86_64 glibc (8 bytes). Its 128-byte zeroed payload exceeds
    // `sizeof(struct tm)` on both supported targets (56 bytes), and
    // `localtime_r` returns null without writing a complete result on
    // failure. Only the first 36 bytes (the nine leading `int` fields, which
    // have identical offsets in glibc and musl `struct tm` layouts) are
    // relied upon; the code reads only through `tm_year` (offsets 0..=23) and
    // never touches padding or trailing fields such as `tm_gmtoff`.
    unsafe {
        let time = epoch_secs;
        let mut storage = TmStorage([0u8; 128]);
        let result = localtime_r(&time, storage.0.as_mut_ptr());
        if result.is_null() {
            return None;
        }
        let read_int = |offset: usize| {
            i32::from_ne_bytes([
                storage.0[offset],
                storage.0[offset + 1],
                storage.0[offset + 2],
                storage.0[offset + 3],
            ])
        };
        let wall = TimeWallClock {
            year: read_int(20).saturating_add(1900),
            month: (read_int(16).saturating_add(1)) as u32,
            day: read_int(12) as u32,
            hour: read_int(8) as u32,
            minute: read_int(4) as u32,
            second: read_int(0) as u32,
        };
        let offset_secs = epoch_from_wall(&wall).saturating_sub(epoch_secs);
        Some((offset_secs, wall))
    }
}

/// Kernel `sys_tz` (`tz_minuteswest`) via a raw `SYS_gettimeofday` syscall.
/// musl's `gettimeofday` wrapper discards the timezone argument, so calling
/// `libc::gettimeofday` would always report zero here; the raw syscall
/// returns the kernel value the FAT driver actually uses.
#[repr(C)]
pub(super) struct KernelTimezone {
    pub(super) minutes_west: libc::c_int,
    pub(super) dst_time: libc::c_int,
}

fn kernel_tz_minuteswest() -> Option<i64> {
    // SAFETY: `timeval` and `KernelTimezone` are writable values of the exact
    // layouts the kernel fills for `struct timeval` / `struct timezone`;
    // both out-pointers stay valid for the duration of the syscall.
    unsafe {
        let mut timeval: libc::timeval = std::mem::zeroed();
        let mut timezone = KernelTimezone {
            minutes_west: 0,
            dst_time: 0,
        };
        let rc = libc::syscall(libc::SYS_gettimeofday, &mut timeval, &mut timezone);
        (rc == 0).then_some(timezone.minutes_west as i64)
    }
}

/// Takes the read-only time-layout snapshot used by `--probe-hw`. This
/// changes no clock, timezone, or filesystem state.
pub fn time_layout_snapshot() -> TimeLayoutSnapshot {
    let (epoch_secs, epoch_nanos) = system_epoch_secs_nanos(SystemTime::now());
    let (libc_offset_secs, libc_wall) = match libc_local_offset(epoch_secs) {
        Some((offset, wall)) => (Some(offset), Some(wall)),
        None => (None, None),
    };
    let (etc_localtime_exists, etc_localtime) = describe_etc_localtime(Path::new("/etc/localtime"));
    TimeLayoutSnapshot {
        epoch_secs,
        epoch_nanos,
        libc_offset_secs,
        libc_wall,
        kernel_tz_minuteswest: kernel_tz_minuteswest(),
        tz_env: env::var("TZ").ok(),
        etc_localtime_exists,
        etc_localtime,
    }
}

/// Linux `sys_settimeofday` rejects `tz_minuteswest` outside `[-15h, +15h]` with `EINVAL`.
const KERNEL_TZ_MAX_MINUTES_WEST: i64 = 15 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KernelTzSyncOutcome {
    /// Kernel `sys_tz` already matched libc localtime; no `settimeofday` syscall was issued.
    AlreadyConsistent { minutes_west: i32 },
    /// Kernel `sys_tz` was updated via the two-step no-warp `SYS_settimeofday` sequence.
    Synced {
        previous_minutes_west: i32,
        new_minutes_west: i32,
        epoch_delta_secs: i64,
    },
    /// `SYS_settimeofday` succeeded, but readback did not match `target_minutes_west`.
    ReadbackMismatch {
        target_minutes_west: i32,
        actual_minutes_west: Option<i64>,
        epoch_delta_secs: i64,
    },
    /// Sync was skipped because libc/kernel timezone was unavailable or out of range.
    Skipped { reason: &'static str },
    /// A raw `SYS_settimeofday` syscall failed (for example `EPERM` without `CAP_SYS_TIME`).
    Failed {
        stage: &'static str,
        target_minutes_west: i32,
        errno: i32,
    },
}

pub(super) fn libc_offset_secs_to_minutes_west(offset_secs: i64) -> Option<i32> {
    let max_secs = KERNEL_TZ_MAX_MINUTES_WEST * 60;
    if !(-max_secs..=max_secs).contains(&offset_secs) {
        return None;
    }
    let minutes_west = -(offset_secs / 60);
    i32::try_from(minutes_west).ok()
}

fn set_kernel_tz_minuteswest(minutes_west: i32) -> Result<(), i32> {
    let timezone = KernelTimezone {
        minutes_west,
        dst_time: 0,
    };
    // SAFETY: `tv` is null so the kernel does not read a `timeval` pointer
    // (avoiding any 32/64-bit `timeval` ABI mismatch); `timezone` is a valid,
    // initialized `#[repr(C)]` `struct timezone` for the duration of the raw
    // `SYS_settimeofday` syscall (musl's `settimeofday` wrapper discards `tz`
    // and returns 0 without invoking the kernel when `tv` is null).
    let rc = unsafe {
        libc::syscall(
            libc::SYS_settimeofday,
            std::ptr::null::<libc::timeval>(),
            &timezone as *const KernelTimezone,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error()
            .raw_os_error()
            .unwrap_or(libc::EINVAL))
    }
}

pub(super) fn sync_kernel_timezone_with<G, S, E>(
    libc_offset_secs: Option<i64>,
    mut get_kernel_tz: G,
    mut set_kernel_tz: S,
    mut read_epoch_secs: E,
) -> KernelTzSyncOutcome
where
    G: FnMut() -> Option<i64>,
    S: FnMut(i32) -> Result<(), i32>,
    E: FnMut() -> i64,
{
    let Some(libc_offset_secs) = libc_offset_secs else {
        return KernelTzSyncOutcome::Skipped {
            reason: "libc_unavailable",
        };
    };
    let Some(current_kernel_tz) = get_kernel_tz() else {
        return KernelTzSyncOutcome::Skipped {
            reason: "kernel_tz_unavailable",
        };
    };
    let Some(target_minutes_west) = libc_offset_secs_to_minutes_west(libc_offset_secs) else {
        return KernelTzSyncOutcome::Skipped {
            reason: "offset_out_of_range",
        };
    };
    let Ok(previous_minutes_west) = i32::try_from(current_kernel_tz) else {
        return KernelTzSyncOutcome::Skipped {
            reason: "kernel_tz_out_of_range",
        };
    };
    if previous_minutes_west == target_minutes_west {
        return KernelTzSyncOutcome::AlreadyConsistent {
            minutes_west: target_minutes_west,
        };
    }

    let epoch_before = read_epoch_secs();
    if let Err(errno) = set_kernel_tz(0) {
        return KernelTzSyncOutcome::Failed {
            stage: "disarm_warp",
            target_minutes_west,
            errno,
        };
    }
    if target_minutes_west != 0 {
        if let Err(errno) = set_kernel_tz(target_minutes_west) {
            return KernelTzSyncOutcome::Failed {
                stage: "apply_tz",
                target_minutes_west,
                errno,
            };
        }
    }
    let epoch_after = read_epoch_secs();
    let epoch_delta_secs = epoch_after.saturating_sub(epoch_before);
    let actual_minutes_west = get_kernel_tz();
    if actual_minutes_west != Some(i64::from(target_minutes_west)) {
        return KernelTzSyncOutcome::ReadbackMismatch {
            target_minutes_west,
            actual_minutes_west,
            epoch_delta_secs,
        };
    }
    KernelTzSyncOutcome::Synced {
        previous_minutes_west,
        new_minutes_west: target_minutes_west,
        epoch_delta_secs,
    }
}

/// Syncs Linux kernel `sys_tz` (`tz_minuteswest`) to the active libc local
/// timezone (`/etc/localtime` / `TZ`) so FAT32 (`/mnt/onboard`) writes local
/// wall-clock timestamps instead of UTC.
///
/// Uses a two-step raw `SYS_settimeofday(NULL, &tz)` sequence: first with
/// `minutes_west = 0` to disarm Linux's one-time boot `warp_clock()`, then
/// with the target offset so `CLOCK_REALTIME` does not jump.
///
/// Only call on the standalone runtime path (never from `--probe-hw`,
/// `--check-assets`, or `--probe-wal`, which run while Nickel is alive).
pub fn sync_kernel_timezone_to_localtime() -> KernelTzSyncOutcome {
    let (epoch_secs, _) = system_epoch_secs_nanos(SystemTime::now());
    let libc_offset_secs = libc_local_offset(epoch_secs).map(|(offset, _)| offset);
    sync_kernel_timezone_with(
        libc_offset_secs,
        kernel_tz_minuteswest,
        set_kernel_tz_minuteswest,
        || system_epoch_secs_nanos(SystemTime::now()).0,
    )
}
