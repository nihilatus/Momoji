pub mod app_replay;
pub mod replay;
pub mod rust_lex;

use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static SANDBOX_SEQ: AtomicU64 = AtomicU64::new(0);

/// Isolated temporary directory for tests that write or build dynamic trees.
///
/// Each instance gets a unique directory under `std::env::temp_dir()` using
/// PID + process-wide atomic sequence + exclusive `create_dir`, preventing
/// collisions across concurrent test threads. Cleaned up automatically on `Drop`.
#[derive(Debug)]
pub struct TestSandbox {
    root: PathBuf,
}

impl TestSandbox {
    pub fn new(label: &str) -> Self {
        let base = std::env::temp_dir();
        let _ = fs::create_dir_all(&base);
        let safe_label = sanitize_label(label);
        let pid = std::process::id();

        loop {
            let seq = SANDBOX_SEQ.fetch_add(1, Ordering::Relaxed);
            let candidate = base.join(format!("momoji-test-{safe_label}-{pid}-{seq}"));
            match fs::create_dir(&candidate) {
                Ok(()) => return Self { root: candidate },
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                Err(err) => panic!(
                    "failed to create test sandbox {}: {err}",
                    candidate.display()
                ),
            }
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn path(&self, relative_path: &str) -> PathBuf {
        self.root.join(validate_relative_path(relative_path))
    }

    pub fn create_dir_all(&self, relative_path: &str) -> PathBuf {
        let path = self.path(relative_path);
        fs::create_dir_all(&path)
            .unwrap_or_else(|err| panic!("failed to create directory {}: {err}", path.display()));
        path
    }

    pub fn write_bytes(&self, relative_path: &str, bytes: &[u8]) -> PathBuf {
        let path = self.path(relative_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|err| {
                panic!("failed to create parent dir {}: {err}", parent.display())
            });
        }
        fs::write(&path, bytes)
            .unwrap_or_else(|err| panic!("failed to write {}: {err}", path.display()));
        path
    }

    pub fn write_text(&self, relative_path: &str, text: &str) -> PathBuf {
        self.write_bytes(relative_path, text.as_bytes())
    }

    /// Copies a single fixture file into the sandbox without modifying `tests/fixtures/`.
    pub fn copy_fixture(
        &self,
        fixture_relative_path: &str,
        sandbox_relative_path: &str,
    ) -> PathBuf {
        let bytes = fixture_bytes(fixture_relative_path);
        self.write_bytes(sandbox_relative_path, &bytes)
    }

    /// Recursively copies a fixture directory into the sandbox without modifying `tests/fixtures/`.
    ///
    /// Refuses symlinks under the fixture directory to maintain cross-platform fixture hygiene.
    pub fn copy_fixture_dir(
        &self,
        fixture_relative_dir: &str,
        sandbox_relative_dir: &str,
    ) -> PathBuf {
        let src_root = fixture_path(fixture_relative_dir);
        let dst_root = self.create_dir_all(sandbox_relative_dir);
        copy_dir_no_symlinks(&src_root, &dst_root);
        dst_root
    }

    #[cfg(unix)]
    pub fn symlink(&self, target: &Path, link_relative_path: &str) -> PathBuf {
        let link_path = self.path(link_relative_path);
        if let Some(parent) = link_path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|err| {
                panic!("failed to create parent dir {}: {err}", parent.display())
            });
        }
        std::os::unix::fs::symlink(target, &link_path).unwrap_or_else(|err| {
            panic!(
                "failed to symlink {} -> {}: {err}",
                link_path.display(),
                target.display()
            )
        });
        link_path
    }
}

impl Drop for TestSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn sanitize_label(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "sandbox".to_string()
    } else {
        cleaned
    }
}

fn validate_relative_path(relative_path: &str) -> &Path {
    let relative = Path::new(relative_path);
    assert!(
        !relative.as_os_str().is_empty()
            && relative
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
        "path must contain only normal relative components: {relative_path:?}"
    );
    relative
}

fn copy_dir_no_symlinks(src: &Path, dst: &Path) {
    let entries = fs::read_dir(src)
        .unwrap_or_else(|err| panic!("failed to read dir {}: {err}", src.display()));
    for entry in entries {
        let entry = entry
            .unwrap_or_else(|err| panic!("failed to read dir entry in {}: {err}", src.display()));
        let src_path = entry.path();
        let meta = fs::symlink_metadata(&src_path)
            .unwrap_or_else(|err| panic!("failed to stat {}: {err}", src_path.display()));
        assert!(
            !meta.file_type().is_symlink(),
            "symlinks are forbidden in tests/fixtures: {}",
            src_path.display()
        );
        let dst_path = dst.join(entry.file_name());
        if meta.is_dir() {
            fs::create_dir_all(&dst_path)
                .unwrap_or_else(|err| panic!("failed to create dir {}: {err}", dst_path.display()));
            copy_dir_no_symlinks(&src_path, &dst_path);
        } else {
            let bytes = fs::read(&src_path)
                .unwrap_or_else(|err| panic!("failed to read {}: {err}", src_path.display()));
            fs::write(&dst_path, bytes)
                .unwrap_or_else(|err| panic!("failed to write {}: {err}", dst_path.display()));
        }
    }
}

/// Fields shared by the hand-built `PairingPrompt` values in Momoji tests.
///
/// The prompt kind, id, and confirmation state deliberately stay in each test:
/// several tests reuse the same device/code fields for different prompt kinds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairingPromptFixture {
    pub device_mac: String,
    pub device_name: String,
    pub code: Option<String>,
    pub entered: Option<u16>,
    pub summary: String,
}

/// One capability `(ev, key)` pair from `input/capabilities/samples.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputCapabilityFixture {
    pub case: String,
    pub ev: String,
    pub key: String,
    pub expect_keyboard: bool,
}

/// One synthetic sysfs input device node from `input/sysfs/device_nodes.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysfsDeviceNodeFixture {
    pub index: usize,
    pub sysfs_target: String,
    pub dev_node: bool,
    pub ev: String,
    pub key: String,
    pub name: String,
}

/// One step in `input/watcher/sysfs_snapshots.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysfsSnapshotStepFixture {
    pub step: String,
    pub entries: Vec<(usize, Option<String>)>,
    pub expect_changed: bool,
    pub expect_appeared: Vec<(usize, String)>,
    pub expect_absent: Vec<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatcherRegistryOp {
    Attach,
    Detach,
}

/// One transition step in `input/watcher/registry_sequences.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatcherRegistryStepFixture {
    pub op: WatcherRegistryOp,
    pub path: String,
    pub name: String,
    pub sysfs_target: String,
    pub handle: Option<String>,
    pub expect_attach: Option<bool>,
    pub expect_cancelled: Option<String>,
    pub expect_gen: Option<u64>,
    pub expect_primary: Option<String>,
    pub expect_removed: Option<bool>,
    pub expect_lifecycle: Option<String>,
}

/// One empirical row from `hardware/lm3630a/native_matrix.tsv`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Lm3630aMatrixEntry {
    pub brightness_pct: u8,
    pub warmth_step: u8,
    pub leda: i32,
    pub ledb: i32,
}

/// One power-off retained-channel sample from `hardware/lm3630a/retained_channels.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lm3630aRetainedChannelsFixture {
    pub case: String,
    pub led: i32,
    pub leda: i32,
    pub ledb: i32,
}

/// Returns a path below `tests/fixtures`, independent of the process cwd.
///
/// Only normal relative path components are accepted so replay/fixture names
/// cannot escape the fixture root.
pub fn fixture_path(relative_path: &str) -> PathBuf {
    let relative = validate_relative_path(relative_path);
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fixtures")
        .join(relative)
}

/// Reads a fixture without changing its bytes.
pub fn fixture_bytes(relative_path: &str) -> Vec<u8> {
    let path = fixture_path(relative_path);
    fs::read(&path).unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

/// Reads a UTF-8 fixture without trimming or normalizing line endings.
pub fn fixture_text(relative_path: &str) -> String {
    let path = fixture_path(relative_path);
    String::from_utf8(fixture_bytes(relative_path))
        .unwrap_or_else(|error| panic!("fixture {} is not UTF-8: {error}", path.display()))
}

/// Returns a path below `tests/replay`, independent of the process cwd.
///
/// Only normal relative path components are accepted so replay names
/// cannot escape the replay root.
pub fn replay_path(relative_path: &str) -> PathBuf {
    let relative = validate_relative_path(relative_path);
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../replay")
        .join(relative)
}

/// Reads a replay file without changing its bytes.
pub fn replay_bytes(relative_path: &str) -> Vec<u8> {
    let path = replay_path(relative_path);
    fs::read(&path).unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
}

/// Reads a UTF-8 replay file without trimming or normalizing line endings.
pub fn replay_text(relative_path: &str) -> String {
    let path = replay_path(relative_path);
    String::from_utf8(replay_bytes(relative_path))
        .unwrap_or_else(|error| panic!("replay {} is not UTF-8: {error}", path.display()))
}

fn parse_bool_strict(value: &str, context: &str) -> bool {
    match value {
        "true" => true,
        "false" => false,
        _ => panic!("invalid boolean {value:?} in {context}"),
    }
}

fn parse_opt_bool_strict(value: &str, context: &str) -> Option<bool> {
    (!value.is_empty()).then(|| parse_bool_strict(value, context))
}

fn parse_opt_string(value: &str) -> Option<String> {
    (!value.is_empty()).then(|| value.to_string())
}

/// Loads one named entry from `bluetooth/pairing/prompts.tsv`.
///
/// Blank `code` and `entered` columns map to `None`; a blank `summary` remains
/// an empty string, matching the original test struct literals.
pub fn pairing_prompt(case: &str) -> PairingPromptFixture {
    const HEADER: &str = "case\tdevice_mac\tdevice_name\tcode\tentered\tsummary";
    let input = fixture_text("bluetooth/pairing/prompts.tsv");
    let mut lines = input.lines();
    assert_eq!(lines.next(), Some(HEADER), "unexpected pairing TSV header");

    let mut matched = None;
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            6,
            "pairing TSV row {} must have 6 columns",
            index + 2
        );
        if fields[0] != case {
            continue;
        }
        assert!(matched.is_none(), "duplicate pairing fixture case {case:?}");
        matched = Some(PairingPromptFixture {
            device_mac: fields[1].to_string(),
            device_name: fields[2].to_string(),
            code: (!fields[3].is_empty()).then(|| fields[3].to_string()),
            entered: if fields[4].is_empty() {
                None
            } else {
                Some(fields[4].parse::<u16>().unwrap_or_else(|error| {
                    panic!("invalid entered value in pairing case {case:?}: {error}")
                }))
            },
            summary: fields[5].to_string(),
        });
    }
    matched.unwrap_or_else(|| panic!("unknown pairing fixture case {case:?}"))
}

/// Loads all capability samples from `input/capabilities/samples.tsv`.
pub fn input_capabilities() -> Vec<InputCapabilityFixture> {
    const HEADER: &str = "case\tev\tkey\texpect_keyboard";
    let input = fixture_text("input/capabilities/samples.tsv");
    let mut lines = input.lines();
    assert_eq!(
        lines.next(),
        Some(HEADER),
        "unexpected input capabilities TSV header"
    );

    let mut items = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            4,
            "input capabilities TSV row {} must have 4 columns",
            index + 2
        );
        let case = fields[0].to_string();
        assert!(
            !items
                .iter()
                .any(|item: &InputCapabilityFixture| item.case == case),
            "duplicate input capability case {case:?}"
        );
        items.push(InputCapabilityFixture {
            expect_keyboard: parse_bool_strict(
                fields[3],
                &format!("input capability row {}", index + 2),
            ),
            case,
            ev: fields[1].to_string(),
            key: fields[2].to_string(),
        });
    }
    items
}

/// Loads one named capability sample from `input/capabilities/samples.tsv`.
pub fn input_capability(case: &str) -> InputCapabilityFixture {
    input_capabilities()
        .into_iter()
        .find(|item| item.case == case)
        .unwrap_or_else(|| panic!("unknown input capability case {case:?}"))
}

/// Loads `class/input/` entry names for one test case from `input/sysfs/event_entries.tsv`.
pub fn input_sysfs_event_entries(case: &str) -> Vec<String> {
    const HEADER: &str = "case\tentry_name";
    let input = fixture_text("input/sysfs/event_entries.tsv");
    let mut lines = input.lines();
    assert_eq!(
        lines.next(),
        Some(HEADER),
        "unexpected sysfs event entries TSV header"
    );

    let mut entries = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            2,
            "sysfs event entries TSV row {} must have 2 columns",
            index + 2
        );
        if fields[0] == case {
            entries.push(fields[1].to_string());
        }
    }
    assert!(
        !entries.is_empty(),
        "unknown or empty sysfs event entries case {case:?}"
    );
    entries
}

/// Materializes `class/input/<entry>` directories for `case` inside `sandbox`.
pub fn materialize_sysfs_event_entries(sandbox: &TestSandbox, case: &str) -> PathBuf {
    let class_input = sandbox.create_dir_all("class/input");
    for entry in input_sysfs_event_entries(case) {
        sandbox.create_dir_all(&format!("class/input/{entry}"));
    }
    class_input
}

/// Loads synthetic sysfs device nodes for `case` from `input/sysfs/device_nodes.tsv`.
pub fn input_sysfs_device_nodes(case: &str) -> Vec<SysfsDeviceNodeFixture> {
    const HEADER: &str = "case\tindex\tsysfs_target\tdev_node\tcap_case\tname";
    let input = fixture_text("input/sysfs/device_nodes.tsv");
    let mut lines = input.lines();
    assert_eq!(
        lines.next(),
        Some(HEADER),
        "unexpected sysfs device nodes TSV header"
    );

    let mut nodes = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            6,
            "sysfs device nodes TSV row {} must have 6 columns",
            index + 2
        );
        if fields[0] != case {
            continue;
        }
        let row_ctx = format!("sysfs device nodes row {}", index + 2);
        let dev_index = fields[1]
            .parse::<usize>()
            .unwrap_or_else(|err| panic!("invalid index {:?} in {row_ctx}: {err}", fields[1]));
        let cap = input_capability(fields[4]);
        nodes.push(SysfsDeviceNodeFixture {
            index: dev_index,
            sysfs_target: fields[2].to_string(),
            dev_node: parse_bool_strict(fields[3], &row_ctx),
            ev: cap.ev,
            key: cap.key,
            name: fields[5].to_string(),
        });
    }
    assert!(
        !nodes.is_empty(),
        "unknown or empty sysfs device nodes case {case:?}"
    );
    nodes
}

/// Materializes a synthetic `/sys` + `/dev/input` tree with Unix symlinks inside `sandbox`.
#[cfg(unix)]
pub fn materialize_sysfs_device_tree(sandbox: &TestSandbox, case: &str) {
    sandbox.create_dir_all("sys/class/input");
    for node in input_sysfs_device_nodes(case) {
        let target_rel = format!("sys/devices/{}", node.sysfs_target);
        sandbox.create_dir_all(&format!("{target_rel}/device/capabilities"));
        let relative_symlink_target = PathBuf::from(format!("../../devices/{}", node.sysfs_target));
        sandbox.symlink(
            &relative_symlink_target,
            &format!("sys/class/input/event{}", node.index),
        );
        sandbox.write_text(&format!("{target_rel}/device/capabilities/ev"), &node.ev);
        sandbox.write_text(&format!("{target_rel}/device/capabilities/key"), &node.key);
        sandbox.write_text(&format!("{target_rel}/device/name"), &node.name);
        if node.dev_node {
            sandbox.write_bytes(&format!("dev/input/event{}", node.index), &[]);
        }
    }
}

fn parse_snapshot_entries(raw: &str, context: &str) -> Vec<(usize, Option<String>)> {
    if raw.is_empty() {
        return Vec::new();
    }
    raw.split(';')
        .map(|item| {
            let (idx_str, target) = item
                .split_once('=')
                .unwrap_or_else(|| panic!("invalid snapshot entry {item:?} in {context}"));
            let idx = idx_str
                .parse::<usize>()
                .unwrap_or_else(|err| panic!("invalid index {idx_str:?} in {context}: {err}"));
            (idx, parse_opt_string(target))
        })
        .collect()
}

fn parse_appeared_entries(raw: &str, context: &str) -> Vec<(usize, String)> {
    parse_snapshot_entries(raw, context)
        .into_iter()
        .map(|(idx, target)| {
            (
                idx,
                target.unwrap_or_else(|| panic!("empty appeared target for {idx} in {context}")),
            )
        })
        .collect()
}

/// Loads sysfs snapshot steps from `input/watcher/sysfs_snapshots.tsv`.
pub fn input_watcher_sysfs_snapshots() -> Vec<SysfsSnapshotStepFixture> {
    const HEADER: &str = "step\tentries\texpect_changed\texpect_appeared\texpect_absent";
    let input = fixture_text("input/watcher/sysfs_snapshots.tsv");
    let mut lines = input.lines();
    assert_eq!(
        lines.next(),
        Some(HEADER),
        "unexpected watcher sysfs snapshots TSV header"
    );

    let mut steps = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            5,
            "watcher sysfs snapshots TSV row {} must have 5 columns",
            index + 2
        );
        let row_ctx = format!("watcher sysfs snapshots row {}", index + 2);
        let expect_absent = if fields[4].is_empty() {
            Vec::new()
        } else {
            fields[4]
                .split(';')
                .map(|idx| {
                    idx.parse::<usize>().unwrap_or_else(|err| {
                        panic!("invalid absent idx {idx:?} in {row_ctx}: {err}")
                    })
                })
                .collect()
        };
        steps.push(SysfsSnapshotStepFixture {
            step: fields[0].to_string(),
            entries: parse_snapshot_entries(fields[1], &row_ctx),
            expect_changed: parse_bool_strict(fields[2], &row_ctx),
            expect_appeared: parse_appeared_entries(fields[3], &row_ctx),
            expect_absent,
        });
    }
    assert!(!steps.is_empty(), "watcher sysfs snapshots TSV is empty");
    steps
}

/// Loads one watcher registry transition sequence from `input/watcher/registry_sequences.tsv`.
pub fn input_watcher_registry_sequence(case: &str) -> Vec<WatcherRegistryStepFixture> {
    const HEADER: &str = "case\top\tpath\tname\tsysfs_target\thandle\texpect_attach\texpect_cancelled\texpect_gen\texpect_primary\texpect_removed\texpect_lifecycle";
    let input = fixture_text("input/watcher/registry_sequences.tsv");
    let mut lines = input.lines();
    assert_eq!(
        lines.next(),
        Some(HEADER),
        "unexpected watcher registry sequences TSV header"
    );

    let mut steps = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            12,
            "watcher registry sequences TSV row {} must have 12 columns",
            index + 2
        );
        if fields[0] != case {
            continue;
        }
        let row_ctx = format!("watcher registry sequence row {}", index + 2);
        let op = match fields[1] {
            "attach" => WatcherRegistryOp::Attach,
            "detach" => WatcherRegistryOp::Detach,
            other => panic!("unknown watcher registry op {other:?} in {row_ctx}"),
        };
        let expect_gen = if fields[8].is_empty() {
            None
        } else {
            Some(fields[8].parse::<u64>().unwrap_or_else(|err| {
                panic!("invalid expect_gen {:?} in {row_ctx}: {err}", fields[8])
            }))
        };
        steps.push(WatcherRegistryStepFixture {
            op,
            path: fields[2].to_string(),
            name: fields[3].to_string(),
            sysfs_target: fields[4].to_string(),
            handle: parse_opt_string(fields[5]),
            expect_attach: parse_opt_bool_strict(fields[6], &row_ctx),
            expect_cancelled: parse_opt_string(fields[7]),
            expect_gen,
            expect_primary: parse_opt_string(fields[9]),
            expect_removed: parse_opt_bool_strict(fields[10], &row_ctx),
            expect_lifecycle: parse_opt_string(fields[11]),
        });
    }
    assert!(
        !steps.is_empty(),
        "unknown or empty watcher registry sequence case {case:?}"
    );
    steps
}

/// Loads the empirical LM3630A matrix from `hardware/lm3630a/native_matrix.tsv`.
pub fn lm3630a_native_matrix() -> Vec<Lm3630aMatrixEntry> {
    const HEADER: &str = "brightness_pct\twarmth_step\tleda\tledb";
    let input = fixture_text("hardware/lm3630a/native_matrix.tsv");
    let mut lines = input.lines();
    assert_eq!(
        lines.next(),
        Some(HEADER),
        "unexpected LM3630A native matrix TSV header"
    );

    let mut entries = Vec::new();
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            4,
            "LM3630A native matrix TSV row {} must have 4 columns",
            index + 2
        );
        let row_ctx = format!("LM3630A native matrix row {}", index + 2);
        entries.push(Lm3630aMatrixEntry {
            brightness_pct: fields[0]
                .parse::<u8>()
                .unwrap_or_else(|err| panic!("invalid brightness_pct in {row_ctx}: {err}")),
            warmth_step: fields[1]
                .parse::<u8>()
                .unwrap_or_else(|err| panic!("invalid warmth_step in {row_ctx}: {err}")),
            leda: fields[2]
                .parse::<i32>()
                .unwrap_or_else(|err| panic!("invalid leda in {row_ctx}: {err}")),
            ledb: fields[3]
                .parse::<i32>()
                .unwrap_or_else(|err| panic!("invalid ledb in {row_ctx}: {err}")),
        });
    }
    assert!(!entries.is_empty(), "LM3630A native matrix TSV is empty");
    entries
}

/// Loads one named sample from `hardware/lm3630a/retained_channels.tsv`.
pub fn lm3630a_retained_channel(case: &str) -> Lm3630aRetainedChannelsFixture {
    const HEADER: &str = "case\tled\tleda\tledb";
    let input = fixture_text("hardware/lm3630a/retained_channels.tsv");
    let mut lines = input.lines();
    assert_eq!(
        lines.next(),
        Some(HEADER),
        "unexpected LM3630A retained channels TSV header"
    );

    let mut matched = None;
    for (index, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<_> = line.split('\t').collect();
        assert_eq!(
            fields.len(),
            4,
            "LM3630A retained channels TSV row {} must have 4 columns",
            index + 2
        );
        if fields[0] != case {
            continue;
        }
        assert!(
            matched.is_none(),
            "duplicate LM3630A retained channel case {case:?}"
        );
        let row_ctx = format!("LM3630A retained channel row {}", index + 2);
        matched = Some(Lm3630aRetainedChannelsFixture {
            case: fields[0].to_string(),
            led: fields[1]
                .parse::<i32>()
                .unwrap_or_else(|err| panic!("invalid led in {row_ctx}: {err}")),
            leda: fields[2]
                .parse::<i32>()
                .unwrap_or_else(|err| panic!("invalid leda in {row_ctx}: {err}")),
            ledb: fields[3]
                .parse::<i32>()
                .unwrap_or_else(|err| panic!("invalid ledb in {row_ctx}: {err}")),
        });
    }
    matched.unwrap_or_else(|| panic!("unknown LM3630A retained channel case {case:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::thread;

    #[test]
    fn fixture_text_and_bytes_preserve_payload_exactly() {
        let relative = "bluetooth/managed_objects/writerdeck_connected__empty_alias_uuid.dbus.txt";
        let text = fixture_text(relative);
        assert!(text.starts_with('\n'));
        assert!(text.ends_with('\n'));
        assert!(!text.contains('\r'));
        assert_eq!(text.as_bytes(), fixture_bytes(relative));
    }

    #[test]
    fn fixture_paths_reject_absolute_and_parent_components() {
        for invalid in ["../outside", "nested/../outside", "/absolute", "."] {
            let result = std::panic::catch_unwind(|| fixture_path(invalid));
            assert!(result.is_err(), "path should be rejected: {invalid:?}");
        }
    }

    #[test]
    fn pairing_prompt_preserves_optional_and_japanese_fields() {
        let prompt = pairing_prompt("hhkb_enter_839201");
        assert_eq!(prompt.device_mac, "E4:17:D8:EC:04:1E");
        assert_eq!(prompt.device_name, "HHKB-Hybrid_1");
        assert_eq!(prompt.code.as_deref(), Some("839201"));
        assert_eq!(prompt.entered, None);
        assert_eq!(prompt.summary, "キーボードで 839201 を入力して Enter");

        let confirm = pairing_prompt("writerdeck_confirm_042815");
        assert_eq!(confirm.code.as_deref(), Some("042815"));
        assert_eq!(confirm.summary, "");
    }

    #[test]
    fn test_sandbox_isolates_concurrent_threads_and_cleans_up_on_drop() {
        let handles: Vec<_> = (0..8)
            .map(|tid| {
                thread::spawn(move || {
                    let mut created = Vec::new();
                    for iter in 0..4 {
                        let sandbox = TestSandbox::new(&format!("thread:{tid}/{iter}"));
                        let root = sandbox.root().to_path_buf();
                        assert!(root.is_dir());
                        let written =
                            sandbox.write_text("nested/file.txt", &format!("{tid}-{iter}"));
                        assert_eq!(
                            fs::read_to_string(&written).unwrap(),
                            format!("{tid}-{iter}")
                        );
                        drop(sandbox);
                        assert!(
                            !root.exists(),
                            "sandbox root {} was not removed on Drop",
                            root.display()
                        );
                        created.push(root);
                    }
                    created
                })
            })
            .collect();

        let all_roots: Vec<PathBuf> = handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect();
        let unique: HashSet<&PathBuf> = all_roots.iter().collect();
        assert_eq!(unique.len(), all_roots.len());
    }

    #[test]
    fn test_sandbox_rejects_traversal_and_copies_fixtures_without_modifying_source() {
        let sandbox = TestSandbox::new("copy_check");
        for invalid in ["../escape", "a/../b", "/abs/path", "."] {
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sandbox.path(invalid)));
            assert!(
                result.is_err(),
                "sandbox path should be rejected: {invalid:?}"
            );
        }

        let copied = sandbox.copy_fixture("input/capabilities/samples.tsv", "caps.tsv");
        assert_eq!(
            fs::read(&copied).unwrap(),
            fixture_bytes("input/capabilities/samples.tsv")
        );

        let copied_dir = sandbox.copy_fixture_dir("input/capabilities", "copied_caps");
        assert_eq!(
            fs::read(copied_dir.join("samples.tsv")).unwrap(),
            fixture_bytes("input/capabilities/samples.tsv")
        );
    }

    #[test]
    fn input_fixtures_load_expected_cases() {
        let full = input_capability("full_keyboard_120013");
        assert_eq!(full.ev, "120013");
        assert_eq!(
            full.key,
            "10000 7 ff9f207a c14057ff febeffdf ffefffff ffffffff fffffffe"
        );
        assert!(full.expect_keyboard);

        let empty_ev = input_capability("empty_ev");
        assert_eq!(empty_ev.ev, "");
        assert!(!empty_ev.expect_keyboard);

        assert_eq!(input_sysfs_event_entries("discovery_high_events").len(), 3);
        assert_eq!(input_sysfs_device_nodes("uhid_discovery_mixed").len(), 5);
        assert_eq!(input_watcher_sysfs_snapshots().len(), 9);
        assert_eq!(
            input_watcher_registry_sequence("lifecycle_transitions").len(),
            6
        );
    }

    #[test]
    fn hardware_lm3630a_fixtures_match_ssot_matrix_and_retained_samples() {
        let matrix = lm3630a_native_matrix();
        assert_eq!(matrix.len(), 37);
        assert!(matrix.contains(&Lm3630aMatrixEntry {
            brightness_pct: 70,
            warmth_step: 5,
            leda: 196,
            ledb: 198,
        }));
        assert!(matrix.contains(&Lm3630aMatrixEntry {
            brightness_pct: 11,
            warmth_step: 0,
            leda: 134,
            ledb: 0,
        }));

        let retained = lm3630a_retained_channel("off_retained_mixed");
        assert_eq!((retained.led, retained.leda, retained.ledb), (0, 177, 153));
    }

    #[test]
    fn replay_json_parser_decodes_escapes_and_rejects_malformed_input() {
        let parsed = replay::parse_json_object_line(
            r#"{"seq":1,"op":"seed_file","rel_path":"dict/user_dict.tsv","content":"あおい\t葵\t人名\t\"主人公・姉\"\\備考\n"}"#,
        )
        .unwrap();
        assert_eq!(replay::obj_req_i64(&parsed, "seq", "test"), 1);
        assert_eq!(
            replay::obj_req_str(&parsed, "content", "test"),
            "あおい\t葵\t人名\t\"主人公・姉\"\\備考\n"
        );

        let unicode =
            replay::parse_json_object_line(r#"{"text":"\u3042\uD83C\uDDEF\uD83C\uDDF5"}"#).unwrap();
        assert_eq!(replay::obj_req_str(&unicode, "text", "test"), "あ🇯🇵");

        assert!(replay::parse_json_object_line(r#"{"a":1,"a":2}"#).is_err());
        assert!(replay::parse_json_object_line("{\"a\":\"raw\nnewline\"}").is_err());
        assert!(replay::is_windows_safe_filename(
            "01_vertical_novel_typesetting.jsonl"
        ));
        assert!(!replay::is_windows_safe_filename("bad:name.jsonl"));
        assert!(!replay::is_windows_safe_filename("CON.jsonl"));
    }
}
