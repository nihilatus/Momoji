use std::cell::Cell;
use std::collections::HashMap;
use std::env;
use std::fmt;
use std::fs::{self, File};
use std::hash::Hash;
use std::io::{self, Write};
#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd};
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::ptr::NonNull;
use std::sync::OnceLock;
use std::time::Duration;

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
    #[cfg(any(test, not(unix)))]
    Owned(Vec<u8>),
    #[cfg(unix)]
    Mmap { ptr: NonNull<u8>, len: usize },
}

// SAFETY: `ByteBacking::Mmap` maps a private read-only (`PROT_READ | MAP_PRIVATE`) region whose
// backing memory is never mutated through `ptr` and remains valid until `Drop` calls `munmap`.
unsafe impl Send for ByteBacking {}
// SAFETY: Concurrent readers only borrow `&[u8]` over an immutable read-only mapping (`PROT_READ`).
unsafe impl Sync for ByteBacking {}

impl ByteBacking {
    #[cfg(unix)]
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

    #[cfg(not(unix))]
    pub fn mmap_file(path: &Path) -> io::Result<Self> {
        let mut file = std::fs::File::open(path)?;
        let len = validate_mmap_len(file.metadata()?.len())?;
        let mut bytes = Vec::with_capacity(len);
        io::Read::read_to_end(&mut file, &mut bytes)?;
        validate_mmap_len(bytes.len() as u64)?;
        Ok(ByteBacking::Owned(bytes))
    }

    pub fn as_slice(&self) -> &[u8] {
        match self {
            #[cfg(any(test, not(unix)))]
            ByteBacking::Owned(v) => v.as_slice(),
            #[cfg(unix)]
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
            #[cfg(any(test, not(unix)))]
            ByteBacking::Owned(_) => {}
            #[cfg(unix)]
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
    #[cfg(unix)]
    {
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
    #[cfg(not(unix))]
    {
        let _ = dir;
        Ok(())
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

pub fn parse_bool_str(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

pub fn env_bool(key: &str) -> Option<bool> {
    let val = env::var(key).ok()?;
    parse_bool_str(&val)
}

pub fn env_flag_enabled(key: &str) -> bool {
    env_bool(key).unwrap_or(false)
}

pub fn perf_debug_enabled() -> bool {
    static PERF_DEBUG: OnceLock<bool> = OnceLock::new();
    *PERF_DEBUG.get_or_init(|| env_flag_enabled("MOMOJI_PERF_DEBUG"))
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

        #[cfg(unix)]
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
        }

        let missing_key = format!("MOMOJI_UNSET_BOOL_KEY_{}", std::process::id());
        assert_eq!(env_bool(&missing_key), None);
        assert!(!env_flag_enabled(&missing_key));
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
}
