use std::cell::Cell;
use std::collections::HashMap;
use std::env;
use std::fmt;
use std::fs::{self, File};
use std::hash::Hash;
use std::io::{self, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub(crate) fn validate_mmap_len(file_len: u64) -> io::Result<usize> {
    let len = usize::try_from(file_len).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "file length exceeds platform address space",
        )
    })?;
    if len == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "empty file"));
    }
    if len > isize::MAX as usize {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file length exceeds slice maximum",
        ));
    }
    Ok(len)
}

#[derive(Debug)]
struct LruEntry<K, V> {
    key: K,
    value: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// An O(1) LRU whose indices remain stable until their entries are removed.
/// The head is the most recently used entry and the tail is the eviction candidate.
#[derive(Debug)]
pub(crate) struct LruCache<K, V> {
    entries: Vec<Option<LruEntry<K, V>>>,
    indices: HashMap<K, usize>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K, V> Default for LruCache<K, V> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            indices: HashMap::new(),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }
}

impl<K: Copy + Eq + Hash, V> LruCache<K, V> {
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity.min(1024)),
            indices: HashMap::with_capacity(capacity.min(1024)),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.indices.len()
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }

    pub(crate) fn contains_key(&self, key: &K) -> bool {
        self.indices.contains_key(key)
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        let index = self.indices.get(key).copied()?;
        self.touch(index);
        self.entries[index].as_ref().map(|entry| &entry.value)
    }

    pub(crate) fn insert(&mut self, key: K, value: V) -> Option<V> {
        if let Some(index) = self.indices.get(&key).copied() {
            let old_value = {
                let entry = self.entries[index]
                    .as_mut()
                    .expect("LRU index must reference a live entry");
                std::mem::replace(&mut entry.value, value)
            };
            self.touch(index);
            return Some(old_value);
        }

        let index = if let Some(index) = self.free.pop() {
            index
        } else {
            let index = self.entries.len();
            self.entries.push(None);
            index
        };
        self.entries[index] = Some(LruEntry {
            key,
            value,
            prev: None,
            next: None,
        });
        let previous = self.indices.insert(key, index);
        debug_assert!(previous.is_none());
        self.link_front(index);
        None
    }

    pub(crate) fn remove(&mut self, key: &K) -> Option<(K, V)> {
        let index = self.indices.remove(key)?;
        self.unlink(index);
        let entry = self.entries[index]
            .take()
            .expect("LRU index must reference a live entry");
        self.free.push(index);
        Some((entry.key, entry.value))
    }

    pub(crate) fn remove_lru(&mut self) -> Option<(K, V)> {
        let key = self.entries[self.tail?]
            .as_ref()
            .expect("LRU tail must reference a live entry")
            .key;
        self.remove(&key)
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.indices.clear();
        self.free.clear();
        self.head = None;
        self.tail = None;
    }

    pub(crate) fn peek(&self, key: &K) -> Option<&V> {
        let index = self.indices.get(key).copied()?;
        self.entries[index].as_ref().map(|entry| &entry.value)
    }

    /// Iterates live keys in slot order (not recency order).
    #[cfg(test)]
    pub(crate) fn keys(&self) -> impl Iterator<Item = &K> {
        self.entries
            .iter()
            .filter_map(|entry| entry.as_ref().map(|entry| &entry.key))
    }

    /// Combined allocated capacity of the entry/index storage.
    #[cfg(test)]
    pub(crate) fn total_capacity(&self) -> usize {
        self.entries.capacity() + self.indices.capacity()
    }

    fn touch(&mut self, index: usize) {
        if self.head == Some(index) {
            return;
        }
        self.unlink(index);
        self.link_front(index);
    }

    fn unlink(&mut self, index: usize) {
        let (prev, next) = {
            let entry = self.entries[index]
                .as_mut()
                .expect("LRU index must reference a live entry");
            let links = (entry.prev, entry.next);
            entry.prev = None;
            entry.next = None;
            links
        };
        if let Some(prev) = prev {
            self.entries[prev]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .next = next;
        } else {
            self.head = next;
        }
        if let Some(next) = next {
            self.entries[next]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .prev = prev;
        } else {
            self.tail = prev;
        }
    }

    fn link_front(&mut self, index: usize) {
        let old_head = self.head;
        {
            let entry = self.entries[index]
                .as_mut()
                .expect("LRU index must reference a live entry");
            entry.prev = None;
            entry.next = old_head;
        }
        if let Some(old_head) = old_head {
            self.entries[old_head]
                .as_mut()
                .expect("LRU link must reference a live entry")
                .prev = Some(index);
        } else {
            self.tail = Some(index);
        }
        self.head = Some(index);
    }
}

/// Backing storage that can either be a zero-copy `mmap` file mapping or an owned `Vec<u8>` (for tests).
pub enum ByteBacking {
    #[cfg(test)]
    Owned(Vec<u8>),
    Mmap {
        ptr: NonNull<u8>,
        len: usize,
    },
}

// SAFETY: `ByteBacking::Mmap` maps a private read-only (`PROT_READ | MAP_PRIVATE`) region whose
// backing memory is never mutated through `ptr` and remains valid until `Drop` calls `munmap`.
unsafe impl Send for ByteBacking {}
// SAFETY: Concurrent readers only borrow `&[u8]` over an immutable read-only mapping (`PROT_READ`).
unsafe impl Sync for ByteBacking {}

impl ByteBacking {
    pub fn mmap_file(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = validate_mmap_len(file.metadata()?.len())?;
        let fd = file.as_fd();
        // SAFETY: `fd` refers to a live open file, `len` is non-zero and validated within `isize::MAX`,
        // `MAP_PRIVATE | PROT_READ` requests a read-only mapping, and offset 0 is page-aligned.
        let raw_ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ,
                libc::MAP_PRIVATE,
                fd.as_raw_fd(),
                0,
            )
        };
        if raw_ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let Some(ptr) = NonNull::new(raw_ptr.cast::<u8>()) else {
            // SAFETY: `raw_ptr` came from a successful `libc::mmap` call with length `len`.
            unsafe { libc::munmap(raw_ptr, len) };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mmap returned null pointer",
            ));
        };
        Ok(ByteBacking::Mmap { ptr, len })
    }

    pub fn as_slice(&self) -> &[u8] {
        match self {
            #[cfg(test)]
            ByteBacking::Owned(v) => v.as_slice(),
            ByteBacking::Mmap { ptr, len } => {
                // SAFETY: `ptr` is non-null, points to a live read-only `mmap` of `*len` bytes
                // (validated <= `isize::MAX`), and is unmapped only in `Drop` after borrows end.
                unsafe { std::slice::from_raw_parts(ptr.as_ptr(), *len) }
            }
        }
    }
}

impl Drop for ByteBacking {
    fn drop(&mut self) {
        match self {
            #[cfg(test)]
            ByteBacking::Owned(_) => {}
            ByteBacking::Mmap { ptr, len } => {
                // SAFETY: `ptr` and `*len` come directly from the matching `libc::mmap` call,
                // and `Drop` executes once when the `ByteBacking` is destroyed.
                unsafe {
                    libc::munmap(ptr.as_ptr().cast(), *len);
                }
            }
        }
    }
}

/// Unicode Variation Selector (SVS / IVS) predicate, shared by the
/// writer grapheme rules and the render font engine so the two
/// definitions can never drift apart.
pub fn is_variation_selector(ch: char) -> bool {
    let cp = ch as u32;
    (0xFE00..=0xFE0F).contains(&cp) || (0xE0100..=0xE01EF).contains(&cp)
}

pub fn append_path_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

pub fn parent_dir_or_current(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

/// Syncs a directory entry after rename/remove while tolerating filesystems
/// (such as Kobo's `/mnt/onboard` FAT32) where directory fsync returns
/// `InvalidInput` or `Unsupported`.
pub fn sync_dir(dir: &Path) -> io::Result<()> {
    let directory = File::open(dir)?;
    match directory.sync_all() {
        Ok(()) => Ok(()),
        Err(error)
            if error.kind() == io::ErrorKind::InvalidInput
                || error.kind() == io::ErrorKind::Unsupported =>
        {
            Ok(())
        }
        Err(error) => Err(error),
    }
}

pub fn write_atomic_with<F>(path: &Path, write_fn: F) -> io::Result<()>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    let parent = parent_dir_or_current(path);
    let tmp = append_path_suffix(path, ".tmp");

    let result = (|| -> io::Result<()> {
        fs::create_dir_all(parent)?;
        {
            let mut file = File::create(&tmp)?;
            write_fn(&mut file)?;
            file.sync_all()?;
        }
        fs::rename(&tmp, path)?;
        sync_dir(parent)?;
        Ok(())
    })();

    if result.is_err() {
        if let Err(cleanup_err) = fs::remove_file(&tmp) {
            if cleanup_err.kind() != io::ErrorKind::NotFound {
                eprintln!(
                    "[storage] Failed to remove temporary file {}: {}",
                    tmp.display(),
                    cleanup_err
                );
            }
        }
    }

    result
}

pub fn write_atomic_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, |file| file.write_all(bytes))
}

pub const ENV_HOME: &str = "MOMOJI_HOME";
pub const ENV_MANAGED_LAUNCHER: &str = "MOMOJI_MANAGED_LAUNCHER";
pub const ENV_PERF_DEBUG: &str = "MOMOJI_PERF_DEBUG";
pub const ENV_BT_DEBUG: &str = "MOMOJI_BT_DEBUG";
pub const ENV_BT_POWER_OFF_ON_SUSPEND: &str = "MOMOJI_BT_POWER_OFF_ON_SUSPEND";
pub const ENV_INPUT_DEBUG: &str = "MOMOJI_INPUT_DEBUG";
pub const ENV_TOUCH_DEV: &str = "MOMOJI_TOUCH_DEV";
pub const ENV_TOUCH_SWAP_XY: &str = "MOMOJI_TOUCH_SWAP_XY";
pub const ENV_TOUCH_MIRROR_X: &str = "MOMOJI_TOUCH_MIRROR_X";
pub const ENV_TOUCH_MIRROR_Y: &str = "MOMOJI_TOUCH_MIRROR_Y";
pub const ENV_BRIGHTNESS_PATH: &str = "MOMOJI_BRIGHTNESS_PATH";
pub const ENV_BRIGHTNESS_MAX: &str = "MOMOJI_BRIGHTNESS_MAX";
pub const ENV_BRIGHTNESS_INVERTED: &str = "MOMOJI_BRIGHTNESS_INVERTED";
pub const ENV_WARMTH_PATH: &str = "MOMOJI_WARMTH_PATH";
pub const ENV_WARMTH_MAX: &str = "MOMOJI_WARMTH_MAX";
pub const ENV_WARMTH_INVERTED: &str = "MOMOJI_WARMTH_INVERTED";
pub const ENV_REQUIRE_REAL_ASSETS: &str = "MOMOJI_REQUIRE_REAL_ASSETS";

/// Process-environment interface shared by the runtime, host tools, and tests.
/// Launcher-private shell variables deliberately do not belong in this list.
pub const ENV_VAR_REGISTRY: &[&str] = &[
    ENV_HOME,
    ENV_MANAGED_LAUNCHER,
    ENV_PERF_DEBUG,
    ENV_BT_DEBUG,
    ENV_BT_POWER_OFF_ON_SUSPEND,
    ENV_INPUT_DEBUG,
    ENV_TOUCH_DEV,
    ENV_TOUCH_SWAP_XY,
    ENV_TOUCH_MIRROR_X,
    ENV_TOUCH_MIRROR_Y,
    ENV_BRIGHTNESS_PATH,
    ENV_BRIGHTNESS_MAX,
    ENV_BRIGHTNESS_INVERTED,
    ENV_WARMTH_PATH,
    ENV_WARMTH_MAX,
    ENV_WARMTH_INVERTED,
    ENV_REQUIRE_REAL_ASSETS,
];

pub fn parse_bool_str(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

fn parse_env_bool_value(key: &str, value: &str) -> Result<bool, String> {
    parse_bool_str(value).ok_or_else(|| {
        format!("invalid {key} value {value:?}; expected 1/0, true/false, yes/no, or on/off")
    })
}

/// Reads a boolean without conflating an unset variable with an invalid value.
pub fn env_bool_checked(key: &str) -> Result<Option<bool>, String> {
    match env::var(key) {
        Ok(value) => parse_env_bool_value(key, &value).map(Some),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(env::VarError::NotUnicode(_)) => Err(format!(
            "{key} must be valid UTF-8 when set; expected 1/0, true/false, yes/no, or on/off"
        )),
    }
}

/// Reads an optional override. Invalid values warn before falling back to the
/// caller's default; use `env_bool_checked` when invalid input must be an error.
pub fn env_bool(key: &str) -> Option<bool> {
    match env_bool_checked(key) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("[env] {error}; using the caller's default");
            None
        }
    }
}

pub fn env_flag_enabled(key: &str) -> bool {
    env_bool(key).unwrap_or(false)
}

pub fn env_bool_or(key: &str, default: bool) -> bool {
    env_bool(key).unwrap_or(default)
}

#[cfg(test)]
fn real_assets_required_from_value(value: Option<&str>) -> Result<bool, String> {
    match value {
        None => Ok(true),
        Some(value) => parse_env_bool_value(ENV_REQUIRE_REAL_ASSETS, value)
            .map_err(|error| format!("{error} (unset defaults to required)")),
    }
}

/// Real-asset tests are strict by default. Setting the flag to false is an
/// explicit request for partial tests; an invalid value is never a skip opt-out.
#[cfg(test)]
pub(crate) fn real_assets_required_for_tests() -> bool {
    let result = match env::var(ENV_REQUIRE_REAL_ASSETS) {
        Ok(value) => real_assets_required_from_value(Some(&value)),
        Err(env::VarError::NotPresent) => real_assets_required_from_value(None),
        Err(env::VarError::NotUnicode(_)) => Err(format!(
            "{ENV_REQUIRE_REAL_ASSETS} must be valid UTF-8 when set; expected 1/0, true/false, yes/no, or on/off (unset defaults to required)"
        )),
    };
    match result {
        Ok(required) => required,
        Err(error) => panic!("{error}"),
    }
}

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

thread_local! {
    static PERF_BODY_RENDER: Cell<(u64, u32)> = const { Cell::new((0, 0)) };
}

pub fn perf_reset_body_render() {
    PERF_BODY_RENDER.with(|cell| cell.set((0, 0)));
}

pub fn perf_record_body_render(elapsed: Duration) {
    let us = duration_us(elapsed);
    PERF_BODY_RENDER.with(|cell| {
        let (sum, count) = cell.get();
        cell.set((sum.saturating_add(us), count.saturating_add(1)));
    });
}

pub fn perf_take_body_render() -> (u64, u32) {
    PERF_BODY_RENDER.with(|cell| cell.replace((0, 0)))
}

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

fn system_epoch_secs_nanos(now: SystemTime) -> (i64, u32) {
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

fn describe_etc_localtime(path: &Path) -> (bool, String) {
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
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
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
fn epoch_from_wall(wall: &TimeWallClock) -> i64 {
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
    // SAFETY: `epoch_secs` lives through the call; the 128-byte zeroed buffer
    // exceeds `sizeof(struct tm)` on both supported targets (56 bytes), and
    // `localtime_r` returns null without writing a complete result on
    // failure. The leading nine `int` fields have identical offsets in
    // glibc and musl `struct tm` layouts.
    unsafe {
        let time = epoch_secs;
        let mut tm_buffer = [0u8; 128];
        let result = localtime_r(&time, tm_buffer.as_mut_ptr());
        if result.is_null() {
            return None;
        }
        let read_int = |offset: usize| {
            i32::from_ne_bytes([
                tm_buffer[offset],
                tm_buffer[offset + 1],
                tm_buffer[offset + 2],
                tm_buffer[offset + 3],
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
struct KernelTimezone {
    minutes_west: libc::c_int,
    dst_time: libc::c_int,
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "momoji_sys_util_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ))
    }

    #[test]
    fn append_path_suffix_preserves_multi_dot_and_non_utf8_names() {
        assert_eq!(
            append_path_suffix(Path::new("/tmp/draft.txt"), ".tmp"),
            PathBuf::from("/tmp/draft.txt.tmp")
        );
        assert_eq!(
            append_path_suffix(Path::new("momoji.conf.bak"), ".tmp"),
            PathBuf::from("momoji.conf.bak.tmp")
        );

        {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;

            let raw = OsStr::from_bytes(b"/tmp/draft_\xff.txt");
            let suffixed = append_path_suffix(Path::new(raw), ".tmp");
            assert_eq!(suffixed.as_os_str().as_bytes(), b"/tmp/draft_\xff.txt.tmp");
        }
    }

    #[test]
    fn parent_dir_or_current_handles_relative_and_nested_paths() {
        assert_eq!(
            parent_dir_or_current(Path::new("file.conf")),
            Path::new(".")
        );
        assert_eq!(
            parent_dir_or_current(Path::new("/a/b.conf")),
            Path::new("/a")
        );
    }

    #[test]
    fn write_atomic_bytes_creates_parents_overwrites_and_leaves_no_tmp() {
        let root = temp_test_dir("write");
        let target = root.join("nested/sub/momoji.conf");
        let tmp = append_path_suffix(&target, ".tmp");

        write_atomic_bytes(&target, b"first=1\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"first=1\n");
        assert!(!tmp.exists());

        write_atomic_bytes(&target, b"second=2\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second=2\n");
        assert!(!tmp.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn write_atomic_with_cleans_up_tmp_and_preserves_existing_on_error() {
        let root = temp_test_dir("err");
        let target = root.join("state.tsv");
        let tmp = append_path_suffix(&target, ".tmp");

        write_atomic_bytes(&target, b"original").unwrap();

        let err = write_atomic_with(&target, |file| {
            file.write_all(b"partial")?;
            Err(io::Error::other("simulated write failure"))
        })
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Other);
        assert_eq!(fs::read(&target).unwrap(), b"original");
        assert!(!tmp.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_bool_str_and_unset_env_bool_cover_expected_inputs() {
        for truthy in ["1", "true", "TRUE", " Yes ", "oN"] {
            assert_eq!(parse_bool_str(truthy), Some(true), "truthy={:?}", truthy);
        }
        for falsy in ["0", "false", "FALSE", " No ", "OfF"] {
            assert_eq!(parse_bool_str(falsy), Some(false), "falsy={:?}", falsy);
        }
        for invalid in ["", "   ", "2", "maybe", "trueish"] {
            assert_eq!(parse_bool_str(invalid), None, "invalid={:?}", invalid);
            let error = parse_env_bool_value("MOMOJI_TEST_FLAG", invalid)
                .expect_err("invalid set values must be distinguishable from unset");
            assert!(error.contains("MOMOJI_TEST_FLAG"), "{error}");
            assert!(error.contains(&format!("{invalid:?}")), "{error}");
        }

        let missing_key = format!("MOMOJI_UNSET_BOOL_KEY_{}", std::process::id());
        assert_eq!(env_bool_checked(&missing_key), Ok(None));
        assert_eq!(env_bool(&missing_key), None);
        assert!(!env_flag_enabled(&missing_key));
        assert!(env_bool_or(&missing_key, true));
        assert!(!env_bool_or(&missing_key, false));
    }

    #[test]
    fn real_assets_policy_defaults_to_required_and_rejects_invalid_values() {
        assert_eq!(real_assets_required_from_value(None), Ok(true));
        for truthy in ["1", "true", "TRUE", " Yes ", "oN"] {
            assert_eq!(
                real_assets_required_from_value(Some(truthy)),
                Ok(true),
                "truthy={truthy:?}"
            );
        }
        for falsy in ["0", "false", "FALSE", " No ", "OfF"] {
            assert_eq!(
                real_assets_required_from_value(Some(falsy)),
                Ok(false),
                "falsy={falsy:?}"
            );
        }
        for invalid in ["", "2", "maybe", "trueish"] {
            let error = real_assets_required_from_value(Some(invalid))
                .expect_err("invalid real-assets flags must not become an opt-out");
            assert!(error.contains(ENV_REQUIRE_REAL_ASSETS), "{error}");
            assert!(error.contains(&format!("{invalid:?}")), "{error}");
            assert!(error.contains("unset defaults to required"), "{error}");
        }
    }

    #[test]
    fn perf_ms_formats_microseconds_with_integer_math() {
        assert_eq!(PerfMs(Duration::from_micros(0)).to_string(), "0.000ms");
        assert_eq!(PerfMs(Duration::from_micros(42)).to_string(), "0.042ms");
        assert_eq!(
            PerfMs(Duration::from_micros(12_345)).to_string(),
            "12.345ms"
        );
        assert_eq!(perf_us_display(1_005).to_string(), "1.005ms");
        assert_eq!(duration_us(Duration::from_micros(9_876)), 9_876);
    }

    #[test]
    fn perf_body_render_accumulator_tracks_and_resets() {
        perf_reset_body_render();
        assert_eq!(perf_take_body_render(), (0, 0));

        perf_record_body_render(Duration::from_micros(120));
        perf_record_body_render(Duration::from_micros(380));
        assert_eq!(perf_take_body_render(), (500, 2));
        assert_eq!(perf_take_body_render(), (0, 0));

        perf_record_body_render(Duration::from_micros(75));
        perf_reset_body_render();
        assert_eq!(perf_take_body_render(), (0, 0));
    }

    #[test]
    fn system_epoch_secs_nanos_handles_post_and_pre_epoch() {
        assert_eq!(
            system_epoch_secs_nanos(UNIX_EPOCH + Duration::new(1, 500)),
            (1, 500)
        );
        assert_eq!(system_epoch_secs_nanos(UNIX_EPOCH), (0, 0));
        // -1.5s floors to secs=-2 with 500ms nanos; -2.0s stays exact.
        assert_eq!(
            system_epoch_secs_nanos(UNIX_EPOCH - Duration::new(1, 500_000_000)),
            (-2, 500_000_000)
        );
        assert_eq!(
            system_epoch_secs_nanos(UNIX_EPOCH - Duration::new(2, 0)),
            (-2, 0)
        );
    }

    #[test]
    fn diagnose_time_layout_classifies_the_three_clock_layers() {
        // JST: libc offset +9h matches kernel minuteswest=-540.
        assert_eq!(
            diagnose_time_layout(Some(32_400), Some(-540), true),
            TimeLayoutDiagnosis::Consistent
        );
        // Both layers UTC and no zone file: legitimately consistent.
        assert_eq!(
            diagnose_time_layout(Some(0), Some(0), false),
            TimeLayoutDiagnosis::Consistent
        );
        // Zone file present but libc still reports UTC.
        assert_eq!(
            diagnose_time_layout(Some(0), Some(-540), true),
            TimeLayoutDiagnosis::LibcOffsetZeroSuspect
        );
        assert_eq!(
            diagnose_time_layout(Some(0), Some(0), true),
            TimeLayoutDiagnosis::LibcOffsetZeroSuspect
        );
        // libc knows JST but the kernel (FAT driver) is still on UTC.
        assert_eq!(
            diagnose_time_layout(Some(32_400), Some(0), true),
            TimeLayoutDiagnosis::KernelTzMismatch
        );
        assert_eq!(
            diagnose_time_layout(None, Some(-540), true),
            TimeLayoutDiagnosis::LibcUnavailable
        );
        assert_eq!(
            diagnose_time_layout(Some(32_400), None, true),
            TimeLayoutDiagnosis::KernelTzUnavailable
        );
        assert_eq!(
            TimeLayoutDiagnosis::KernelTzMismatch.as_str(),
            "kernel_tz_mismatch"
        );
    }

    #[test]
    fn epoch_from_wall_matches_known_instants() {
        // 1970-01-01 09:00 wall (JST epoch start) is 32400 as-if-UTC.
        assert_eq!(
            epoch_from_wall(&TimeWallClock {
                year: 1970,
                month: 1,
                day: 1,
                hour: 9,
                minute: 0,
                second: 0,
            }),
            32_400
        );
        // 2026-12-18 19:00 wall == 2026-12-18T10:00:00Z == 1797620400.
        assert_eq!(
            epoch_from_wall(&TimeWallClock {
                year: 2026,
                month: 12,
                day: 18,
                hour: 19,
                minute: 0,
                second: 0,
            }),
            1_797_620_400
        );
        assert_eq!(days_from_civil(1970, 1, 1), 0);
    }

    #[test]
    fn describe_etc_localtime_reports_missing_path() {
        let root = temp_test_dir("tzprobe");
        let missing = root.join("localtime");
        assert_eq!(
            describe_etc_localtime(&missing),
            (false, "missing".to_string())
        );
        let _ = fs::remove_dir_all(&root);
    }
}
