//! Repository hygiene guard (pure `std` lexer from `momoji-test-support`, no external crates).
//!
//! Like `arch_deps.rs`, this test locates the workspace root from
//! `CARGO_MANIFEST_DIR` and builds every path with `Path`/`PathBuf`.
//! All hosts are Linux (local WSL2 / cloud AI / GitHub Actions Ubuntu).
//! It enforces:
//!
//! 1. `momoji` direct runtime dependencies stay on the allowlist
//!    (`libc`, `swash`, `unicode-segmentation`, `zbus`) and `zbus` keeps
//!    `default-features = false` with `async-io` + `blocking-api`.
//! 2. FAT32 / cross-OS file hygiene (protects Kobo FAT32 `/mnt/onboard`
//!    and files copied across systems, including from Windows hosts):
//!    no forbidden file name characters (`<>:"/\|?*`), trailing
//!    dots/spaces, reserved device names, same-dir case-only collisions,
//!    or symlinks; text files carry no UTF-8 BOM and no CRLF.
//! 3. Root `Cargo.toml` `rust-version` matches `rust-toolchain.toml`
//!    `channel`.
//! 4. Relative Markdown links in every `AGENTS.md` / `README.md` and
//!    every Markdown file under `docs/` resolve.
//!    (Fenced code blocks, HTML comments, external URLs, and pure
//!    `#anchor` links are skipped; `#anchor` suffixes are stripped.)
//! 5. Non-test, non-comment string literals in `momoji/src/` never
//!    reference `/var/log` or `/var/lib`.
//! 6. Non-test Rust code uses the central `MOMOJI_*` env registry rather than
//!    raw names outside `sys_util.rs`; registry entries are unique and documented.
//! 7. Non-test `momoji/src/` uses no blanket `allow`: no inner
//!    `#![allow(...)]` attribute (whitespace-insensitive) and no
//!    `allow(warnings)` / `allow(clippy::all)` anywhere in an
//!    attribute list (including `cfg_attr(...)` and multi-item
//!    lists). Pinpoint allows such as
//!    `#[allow(clippy::too_many_arguments)]` remain permitted.
//! 8. Repo paths in check-4 Markdown resolve; link `#fragment`s match heading slugs.
//! 9. `lib.rs` keeps the Linux-only `compile_error!` guard.
//! 10. CI push / pull-request path filters cover root guidance, README, docs,
//!     and the LLM context packer.
//! 11. Root `AGENTS.md` stays within its byte budget (`ROOT_AGENTS_MD_MAX_BYTES`).
//! 12. Non-test runtime code in `momoji/src/` performs direct file writes
//!     (`fs::write`, `File::create`/`File::options`, `OpenOptions::new`,
//!     `fs::rename`, `.sync_all()`/`.sync_data()`) only in the allowlisted
//!     designated paths: the `sys_util` atomic-write helpers, the WAL
//!     append/slab contract, the sole draft write path and recovery
//!     adoption in `writer/drafts/`, `/tmp` log trimming in `main.rs`, and
//!     device-node writers (sysfs, `/proc`, `/dev/fb0`, `/dev/wmtWifi`).
//!     Persistent data otherwise goes through `sys_util` atomic helpers
//!     (FAT32 has no directory `fsync`; see SSOT §1/§6).
//! 13. Non-test product-line ratchet: new files stay at or below 600
//!     product lines in `momoji/src/` and 700 in `xtask/src/`; legacy
//!     oversized files may only shrink (`LEGACY_MAX_LINES_*`).
//! 14. `clippy::too_many_arguments` allow/expect ratchet in non-test
//!     `momoji/src/` (only shrinks; stale entries fail).
//! 15. Pure, writer, and view layers (`kernel/`, `sys_util/`, `ui/`,
//!     `writer/`) ban `thread_local!`, `static mut`, and `static` items
//!     containing interior mutability (read-only `OnceLock<T>` is allowed).
//! 16. Pure view layer (`ui/`) forbids `&mut` references (including
//!     lifetime-qualified `&'a mut`) to business/cache/viewport types
//!     (`WriterViewport`, `PaneLayoutCache`, `WriterDocumentBuffer`,
//!     `JapaneseImeController`, `DraftRepository`).
//!
//! `unsafe` safety documentation and `println!` usage are enforced separately
//! by Clippy through `momoji/Cargo.toml` and `clippy.toml`.

use momoji::sys_util::ENV_VAR_REGISTRY;
use momoji_test_support::rust_lex::{count_product_lines, mask_test_code};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

const ALLOWED_DIRECT_DEPENDENCIES: [&str; 4] = ["libc", "swash", "unicode-segmentation", "zbus"];

const SKIPPED_DIR_NAMES: [&str; 5] = [".git", "target", "dist", "downloads", "vendor"];

const BINARY_EXTENSIONS: [&str; 24] = [
    "png", "jpg", "jpeg", "gif", "ico", "bmp", "ttf", "otf", "woff", "woff2", "bin", "pdf", "zip",
    "gz", "xz", "bz2", "7z", "exe", "dll", "so", "dylib", "class", "jar", "mp4",
];

const RESERVED_DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

const VAR_PATH_NEEDLES: [&str; 2] = ["/var/log", "/var/lib"];

fn workspace_root() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    manifest_dir
        .parent()
        .unwrap_or_else(|| {
            panic!(
                "cannot locate workspace root from {}",
                manifest_dir.display()
            )
        })
        .to_path_buf()
}

fn read_text_file(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

fn assert_no_violations(check: &str, violations: &[String]) {
    assert!(
        violations.is_empty(),
        "{check} violations found:\n{}\n\
         Fix the change, not this guard: editing this test or its allowlist to pass \
         is forbidden; if the rule blocks legitimate work, propose a rule change \
         (root AGENTS.md §5).",
        violations.join("\n")
    );
}

// ---------------------------------------------------------------------------
// 2. Workspace file walk + file-name / text hygiene
// ---------------------------------------------------------------------------

fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end();
    let upper = stem.to_ascii_uppercase();
    RESERVED_DEVICE_NAMES.contains(&upper.as_str())
}

fn filename_violation_reasons(name: &str) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if name.chars().any(|c| "<>:\"/\\|?*".contains(c)) {
        reasons.push("contains a FAT32/cross-OS-forbidden character (<>:\"/\\|?*)");
    }
    if name.ends_with(' ') || name.ends_with('.') {
        reasons.push("ends with a space or dot");
    }
    if is_reserved_device_name(name) {
        reasons.push("is a reserved device name");
    }
    reasons
}

/// Split a relative path into its normal components (lossy strings).
fn relative_path_components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// File-name violations for *every* component of a relative path, so a
/// forbidden or reserved directory name is caught just like a bad file
/// name, not only the leaf component.
fn relative_path_name_violations(root: &Path, relative: &Path) -> Vec<String> {
    let mut violations = Vec::new();
    for component in relative_path_components(relative) {
        for reason in filename_violation_reasons(&component) {
            violations.push(format!(
                "{}: path component `{component}` {reason}",
                root.join(relative).display()
            ));
        }
    }
    violations
}

/// Same-directory case-only collisions across every level of the given
/// relative paths. Each component is keyed by its (case-preserved)
/// parent prefix plus its lowercased name, so collisions between
/// directories (`Src/` vs `src/`) and between files (`Foo.rs` vs
/// `foo.rs`) are both reported.
fn case_collision_violations(relative_paths: &[PathBuf]) -> Vec<String> {
    let mut sorted: Vec<PathBuf> = relative_paths.to_vec();
    sorted.sort();
    let mut seen: HashMap<(String, String), String> = HashMap::new();
    let mut reported: HashSet<(String, String)> = HashSet::new();
    let mut violations = Vec::new();
    for path in &sorted {
        let components = relative_path_components(path);
        for index in 0..components.len() {
            let parent = components[..index].join("/");
            let name = &components[index];
            let key = (parent.clone(), name.to_lowercase());
            match seen.get(&key) {
                Some(previous) if previous != name => {
                    if reported.insert(key) {
                        let where_ = if parent.is_empty() {
                            "workspace root".to_string()
                        } else {
                            format!("directory `{parent}`")
                        };
                        violations.push(format!(
                            "case-only collision in {where_} between `{previous}` and `{name}`"
                        ));
                    }
                }
                Some(_) => {}
                None => {
                    seen.insert(key, name.clone());
                }
            }
        }
    }
    violations
}

/// List workspace files via git, honoring `.gitignore` while still
/// including not-yet-added files. Returns `None` when git is unavailable
/// or the command fails, so callers can fall back to a recursive walk.
fn git_listed_relative_paths(root: &Path) -> Option<Vec<PathBuf>> {
    let output = Command::new("git")
        .current_dir(root)
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut paths: Vec<PathBuf> = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|chunk| !chunk.is_empty())
        .map(|chunk| PathBuf::from(String::from_utf8_lossy(chunk).into_owned()))
        .collect();
    paths.sort();
    paths.dedup();
    Some(paths)
}

fn collect_workspace_files(root: &Path) -> (Vec<PathBuf>, Vec<String>) {
    if let Some(relative_paths) = git_listed_relative_paths(root) {
        let mut files = Vec::new();
        let mut violations = Vec::new();
        let mut checked_paths: Vec<PathBuf> = Vec::new();
        for relative in &relative_paths {
            let components = relative_path_components(relative);
            if components
                .iter()
                .any(|c| SKIPPED_DIR_NAMES.contains(&c.as_str()))
            {
                continue;
            }
            checked_paths.push(relative.clone());
            violations.extend(relative_path_name_violations(root, relative));
            let absolute = root.join(relative);
            let metadata = match fs::symlink_metadata(&absolute) {
                Ok(metadata) => metadata,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    // Locally deleted but not yet staged: nothing to scan.
                    continue;
                }
                Err(err) => {
                    violations.push(format!("cannot stat {}: {err}", absolute.display()));
                    continue;
                }
            };
            if metadata.file_type().is_symlink() {
                violations.push(format!(
                    "{}: symlinks are forbidden in the repository",
                    absolute.display()
                ));
                continue;
            }
            if metadata.is_file() {
                files.push(absolute);
            }
        }
        violations.extend(case_collision_violations(&checked_paths));
        files.sort();
        violations.sort();
        return (files, violations);
    }

    let mut files = Vec::new();
    let mut violations = Vec::new();
    collect_dir(root, &mut files, &mut violations);
    files.sort();
    violations.sort();
    (files, violations)
}

fn collect_dir(dir: &Path, files: &mut Vec<PathBuf>, violations: &mut Vec<String>) {
    let read_dir = match fs::read_dir(dir) {
        Ok(read_dir) => read_dir,
        Err(err) => {
            violations.push(format!("cannot read directory {}: {err}", dir.display()));
            return;
        }
    };
    let mut entries: Vec<PathBuf> = Vec::new();
    for entry in read_dir {
        match entry {
            Ok(entry) => entries.push(entry.path()),
            Err(err) => violations.push(format!("cannot read entry in {}: {err}", dir.display())),
        }
    }
    entries.sort();

    // Same-directory case-only collisions (case-insensitive filesystems
    // used when copying files to/from FAT32 would clash).
    let mut by_lowercase: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        let name = entry
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let key = name.to_lowercase();
        if let Some(previous) = by_lowercase.get(&key) {
            if *previous != name {
                violations.push(format!(
                    "{}: case-only filename collision between `{previous}` and `{name}`",
                    dir.display()
                ));
            }
        } else {
            by_lowercase.insert(key, name);
        }
    }

    for entry in entries {
        let name = entry
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        for reason in filename_violation_reasons(&name) {
            violations.push(format!("{}: file name `{name}` {reason}", entry.display()));
        }
        let metadata = match fs::symlink_metadata(&entry) {
            Ok(metadata) => metadata,
            Err(err) => {
                violations.push(format!("cannot stat {}: {err}", entry.display()));
                continue;
            }
        };
        let file_type = metadata.file_type();
        if file_type.is_symlink() {
            violations.push(format!(
                "{}: symlinks are forbidden in the repository",
                entry.display()
            ));
            continue;
        }
        if file_type.is_dir() {
            if SKIPPED_DIR_NAMES.contains(&name.as_str()) {
                continue;
            }
            collect_dir(&entry, files, violations);
        } else if file_type.is_file() {
            files.push(entry);
        }
    }
}

fn is_binary_extension(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    BINARY_EXTENSIONS.contains(&ext.as_str())
}

fn text_hygiene_violations(path: &Path, bytes: &[u8]) -> Vec<String> {
    let mut violations = Vec::new();
    if bytes.starts_with(b"\xef\xbb\xbf") {
        violations.push(format!(
            "{}: text file starts with a UTF-8 BOM",
            path.display()
        ));
    }
    if bytes.windows(2).any(|pair| pair == b"\r\n") {
        violations.push(format!(
            "{}: text file contains CRLF line endings (LF required)",
            path.display()
        ));
    }
    violations
}

#[test]
fn workspace_file_names_and_text_encoding_are_clean() {
    let root = workspace_root();
    let (files, mut violations) = collect_workspace_files(&root);
    assert!(
        !files.is_empty(),
        "no workspace files found under {}",
        root.display()
    );
    for file in &files {
        if is_binary_extension(file) {
            continue;
        }
        let bytes = match fs::read(file) {
            Ok(bytes) => bytes,
            Err(err) => {
                violations.push(format!("cannot read {}: {err}", file.display()));
                continue;
            }
        };
        // Files containing NUL bytes are binary payloads regardless of
        // extension (for example generated fixtures) and are skipped.
        if bytes.iter().take(8192).any(|byte| *byte == 0) {
            continue;
        }
        violations.extend(text_hygiene_violations(file, &bytes));
    }
    assert_no_violations("workspace file hygiene", &violations);
}

// ---------------------------------------------------------------------------
// 1. Cargo.toml direct-dependency allowlist + zbus features
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct TomlEntry {
    name: String,
    value: String,
}

fn strip_toml_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    for c in line.chars() {
        if let Some(quote) = in_string {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' && quote == '"' {
                escaped = true;
            } else if c == quote {
                in_string = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => {
                in_string = Some(c);
                out.push(c);
            }
            '#' => break,
            _ => out.push(c),
        }
    }
    out
}

fn toml_is_balanced(value: &str) -> bool {
    let mut depth_brace = 0i32;
    let mut depth_bracket = 0i32;
    let mut in_string: Option<char> = None;
    let mut escaped = false;
    for c in value.chars() {
        if let Some(quote) = in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' && quote == '"' {
                escaped = true;
            } else if c == quote {
                in_string = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => in_string = Some(c),
            '{' => depth_brace += 1,
            '}' => depth_brace -= 1,
            '[' => depth_bracket += 1,
            ']' => depth_bracket -= 1,
            _ => {}
        }
    }
    depth_brace <= 0 && depth_bracket <= 0
}

fn normalize_toml_key(raw: &str) -> String {
    let key = raw.trim();
    if key.len() >= 2
        && ((key.starts_with('"') && key.ends_with('"'))
            || (key.starts_with('\'') && key.ends_with('\'')))
    {
        key[1..key.len() - 1].to_string()
    } else {
        key.to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DependencySectionKind {
    /// Not a runtime-dependency section (includes dev/build sections).
    Ignore,
    /// `key = value` entries live directly in this section.
    KeyEntries,
    /// `[dependencies.<crate>]` / `[target.<cfg>.dependencies.<crate>]`:
    /// the crate name comes from the section header and the body lines
    /// (`version = ...`, `features = [...]`, ...) form its value.
    SubTable,
}

/// Split a dotted TOML key path on `.` separators that sit outside
/// quotes, normalizing each segment (so `'cfg(target_os = "linux")'`
/// stays a single segment).
fn split_toml_dotted_key(section: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for c in section.chars() {
        if in_double {
            current.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_double = false;
            }
            continue;
        }
        if in_single {
            current.push(c);
            if c == '\'' {
                in_single = false;
            }
            continue;
        }
        match c {
            '\'' => {
                in_single = true;
                current.push(c);
            }
            '"' => {
                in_double = true;
                current.push(c);
            }
            '.' => {
                segments.push(normalize_toml_key(&current));
                current.clear();
            }
            _ => current.push(c),
        }
    }
    segments.push(normalize_toml_key(&current));
    segments
}

/// Classify a section header for the runtime-dependency scan. When
/// `wanted_section` is `dependencies`, this collects `[dependencies]`,
/// `[dependencies.<crate>]`, `[target.<cfg>.dependencies]`, and
/// `[target.<cfg>.dependencies.<crate>]`, while strictly excluding every
/// `dev-dependencies` / `build-dependencies` variant.
fn dependency_section_kind(
    section: &str,
    wanted_section: &str,
) -> (DependencySectionKind, Option<String>) {
    if wanted_section == "dependencies" {
        let segments = split_toml_dotted_key(section);
        let is_target_dependencies = segments.len() >= 3
            && segments[0] == "target"
            && segments[segments.len() - 1] == "dependencies";
        let is_target_subtable =
            segments.len() == 4 && segments[0] == "target" && segments[2] == "dependencies";
        if segments.len() == 1 && segments[0] == "dependencies" {
            return (DependencySectionKind::KeyEntries, None);
        }
        if segments.len() == 2 && segments[0] == "dependencies" {
            return (DependencySectionKind::SubTable, Some(segments[1].clone()));
        }
        if is_target_dependencies && segments.len() == 3 {
            return (DependencySectionKind::KeyEntries, None);
        }
        if is_target_subtable {
            return (DependencySectionKind::SubTable, Some(segments[3].clone()));
        }
    } else if section == wanted_section {
        return (DependencySectionKind::KeyEntries, None);
    }
    (DependencySectionKind::Ignore, None)
}

/// Parse runtime dependency entries. With `wanted_section ==
/// "dependencies"` this collects plain `[dependencies]` keys,
/// `[dependencies.<crate>]` subtables, and the target-specific
/// `[target.<cfg>.dependencies]` / `[target.<cfg>.dependencies.<crate>]`
/// forms (dev/build dependency sections are excluded). Multi-line
/// inline tables / arrays are accumulated until braces and brackets
/// balance again.
fn parse_toml_section_entries(toml: &str, wanted_section: &str) -> Vec<TomlEntry> {
    let mut entries: Vec<TomlEntry> = Vec::new();
    let mut kind = DependencySectionKind::Ignore;
    let mut current: Option<TomlEntry> = None;

    let flush = |current: &mut Option<TomlEntry>, entries: &mut Vec<TomlEntry>| {
        if let Some(entry) = current.take() {
            entries.push(entry);
        }
    };

    for raw_line in toml.lines() {
        let line = strip_toml_comment(raw_line);
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.starts_with("[[") {
            flush(&mut current, &mut entries);
            let section = trimmed
                .trim_start_matches('[')
                .trim_end_matches(']')
                .trim()
                .to_string();
            let (new_kind, subtable_name) = dependency_section_kind(&section, wanted_section);
            kind = new_kind;
            if kind == DependencySectionKind::SubTable {
                current = Some(TomlEntry {
                    name: subtable_name.unwrap_or_default(),
                    value: String::new(),
                });
            }
            continue;
        }
        match kind {
            DependencySectionKind::Ignore => continue,
            DependencySectionKind::SubTable => {
                if trimmed.is_empty() {
                    continue;
                }
                let entry = current.as_mut().expect("subtable entry");
                if !entry.value.is_empty() {
                    entry.value.push('\n');
                }
                entry.value.push_str(trimmed);
            }
            DependencySectionKind::KeyEntries => {
                if trimmed.is_empty() {
                    continue;
                }
                if current.is_none() {
                    if let Some(eq) = line.find('=') {
                        let key = normalize_toml_key(&line[..eq]);
                        if !key.is_empty() && !key.contains(char::is_whitespace) {
                            current = Some(TomlEntry {
                                name: key,
                                value: line[eq + 1..].trim().to_string(),
                            });
                            let entry = current.as_ref().expect("just inserted");
                            if toml_is_balanced(&entry.value) {
                                flush(&mut current, &mut entries);
                            }
                            continue;
                        }
                    }
                    continue;
                }
                let entry = current.as_mut().expect("current entry");
                entry.value.push('\n');
                entry.value.push_str(trimmed);
                if toml_is_balanced(&entry.value) {
                    flush(&mut current, &mut entries);
                }
            }
        }
    }
    flush(&mut current, &mut entries);
    entries
}

fn direct_dependency_violations(entries: &[TomlEntry]) -> Vec<String> {
    let mut violations = Vec::new();
    for entry in entries {
        if !ALLOWED_DIRECT_DEPENDENCIES.contains(&entry.name.as_str()) {
            violations.push(format!(
                "momoji direct dependency `{}` is not on the allowlist {:?}",
                entry.name, ALLOWED_DIRECT_DEPENDENCIES
            ));
        }
    }
    violations
}

fn zbus_violations(entries: &[TomlEntry]) -> Vec<String> {
    let mut violations = Vec::new();
    let zbus_entries: Vec<&TomlEntry> = entries
        .iter()
        .filter(|entry| entry.name == "zbus")
        .collect();
    if zbus_entries.is_empty() {
        violations.push("momoji `[dependencies]` has no `zbus` entry to verify".to_string());
        return violations;
    }
    // Every `zbus` entry must satisfy the configuration, whether it was
    // written inline under `[dependencies]`, as a
    // `[dependencies.zbus]` subtable, or target-specifically.
    for zbus in zbus_entries {
        // Whitespace-free form: `zbus={version="5",default-features=false,features=["async-io",...]}`
        let compact: String = zbus.value.chars().filter(|c| !c.is_whitespace()).collect();
        if !compact.contains("default-features=false") {
            violations.push(format!(
                "zbus must keep `default-features = false` (found: {})",
                zbus.value.trim()
            ));
        }
        for feature in ["async-io", "blocking-api"] {
            let double_quoted = format!("\"{feature}\"");
            let single_quoted = format!("'{feature}'");
            if !compact.contains(&double_quoted) && !compact.contains(&single_quoted) {
                violations.push(format!(
                    "zbus features must include `{feature}` (found: {})",
                    zbus.value.trim()
                ));
            }
        }
    }
    violations
}

#[test]
fn momoji_direct_dependencies_match_allowlist_and_zbus_features() {
    let root = workspace_root();
    let manifest = root.join("momoji").join("Cargo.toml");
    let toml = read_text_file(&manifest);
    let entries = parse_toml_section_entries(&toml, "dependencies");
    assert!(
        !entries.is_empty(),
        "no [dependencies] entries parsed from {}",
        manifest.display()
    );
    let mut violations = direct_dependency_violations(&entries);
    violations.extend(zbus_violations(&entries));
    assert_no_violations("momoji direct dependencies", &violations);
}

// ---------------------------------------------------------------------------
// 3. Toolchain version alignment
// ---------------------------------------------------------------------------

fn parse_toml_string_value(raw: &str) -> Option<String> {
    let value = raw.trim();
    if let Some(rest) = value.strip_prefix('"') {
        let mut out = String::new();
        let mut escaped = false;
        for c in rest.chars() {
            if escaped {
                out.push(c);
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                return Some(out);
            } else {
                out.push(c);
            }
        }
        None
    } else if let Some(rest) = value.strip_prefix('\'') {
        rest.split('\'').next().map(|s| s.to_string())
    } else {
        None
    }
}

fn toml_string_in_section(toml: &str, wanted_section: &str, wanted_key: &str) -> Option<String> {
    let mut current_section = String::new();
    for raw_line in toml.lines() {
        let line = strip_toml_comment(raw_line);
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.starts_with("[[") {
            current_section = trimmed
                .trim_start_matches('[')
                .trim_end_matches(']')
                .trim()
                .to_string();
            continue;
        }
        if current_section != wanted_section {
            continue;
        }
        let Some(eq) = line.find('=') else { continue };
        if normalize_toml_key(&line[..eq]) != wanted_key {
            continue;
        }
        return parse_toml_string_value(&line[eq + 1..]);
    }
    None
}

fn toolchain_violations(workspace_toml: &str, toolchain_toml: &str) -> Vec<String> {
    let mut violations = Vec::new();
    let rust_version = toml_string_in_section(workspace_toml, "workspace.package", "rust-version");
    let channel = toml_string_in_section(toolchain_toml, "toolchain", "channel");
    match (&rust_version, &channel) {
        (Some(version), Some(channel)) => {
            if version != channel {
                violations.push(format!(
                    "rust-version `{version}` in workspace Cargo.toml does not match \
                     toolchain channel `{channel}` in rust-toolchain.toml"
                ));
            }
        }
        _ => violations.push(format!(
            "could not parse rust-version ({rust_version:?}) or toolchain channel ({channel:?})"
        )),
    }
    violations
}

#[test]
fn toolchain_channel_matches_workspace_rust_version() {
    let root = workspace_root();
    let workspace_toml = read_text_file(&root.join("Cargo.toml"));
    let toolchain_toml = read_text_file(&root.join("rust-toolchain.toml"));
    let violations = toolchain_violations(&workspace_toml, &toolchain_toml);
    assert_no_violations("toolchain alignment", &violations);
}

// ---------------------------------------------------------------------------
// 4. Markdown relative-link check (AGENTS.md / README.md / docs/*.md)
// ---------------------------------------------------------------------------

fn strip_html_comments(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '<'
            && i + 3 < chars.len()
            && chars[i + 1] == '!'
            && chars[i + 2] == '-'
            && chars[i + 3] == '-'
        {
            // Consume the opening `<!--`, then everything through the
            // closing `-->` (or EOF), preserving newlines. All three
            // characters of `-->` are blanked and skipped together so
            // no `->` residue survives into the scanned text.
            out.extend(std::iter::repeat_n(' ', 4));
            i += 4;
            while i < chars.len() {
                if chars[i] == '-'
                    && i + 2 < chars.len()
                    && chars[i + 1] == '-'
                    && chars[i + 2] == '>'
                {
                    out.extend(std::iter::repeat_n(' ', 3));
                    i += 3;
                    break;
                }
                out.push(if chars[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out.into_iter().collect()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or_default();
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_link_destination(raw: &str) -> String {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('<') {
        if let Some(end) = rest.find('>') {
            return rest[..end].to_string();
        }
        return rest.to_string();
    }
    raw.split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

fn relative_markdown_target(destination: &str) -> Option<String> {
    let lower = destination.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || destination.starts_with('#')
        || destination.starts_with("//")
    {
        return None;
    }
    let path = destination.split('#').next().unwrap_or_default();
    if path.is_empty() {
        return None;
    }
    Some(percent_decode(path))
}

/// Extract `(destination, 1-based line)` for every Markdown link
/// `[text](destination)`, skipping fenced code blocks, HTML comments, and
/// inline code spans (`` `...` `` / `` ``...`` ``). Destinations are raw
/// (external URLs included); callers classify them.
fn extract_markdown_link_destinations(content: &str) -> Vec<(String, Option<String>, usize)> {
    let without_comments = strip_html_comments(content);
    let mut links = Vec::new();
    let mut in_fence = false;
    for (index, line) in without_comments.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let bytes = line.as_bytes();
        let mut cursor = 0usize;
        while cursor < line.len() {
            let link_at = line[cursor..].find("](").map(|rel| cursor + rel);
            let tick_at = line[cursor..].find('`').map(|rel| cursor + rel);
            // Skip an inline code span that starts before the next link:
            // count the opening backtick run, then find a closing run of
            // exactly the same length. An unclosed run is literal text,
            // so scanning resumes right after it.
            if let Some(tick) = tick_at {
                if link_at.is_none_or(|link| tick < link) {
                    let mut run_end = tick;
                    while run_end < bytes.len() && bytes[run_end] == b'`' {
                        run_end += 1;
                    }
                    let run_len = run_end - tick;
                    let mut scan = run_end;
                    let mut span_end: Option<usize> = None;
                    while scan < bytes.len() {
                        let Some(rel) = line[scan..].find('`') else {
                            break;
                        };
                        let close_start = scan + rel;
                        let mut close_end = close_start;
                        while close_end < bytes.len() && bytes[close_end] == b'`' {
                            close_end += 1;
                        }
                        if close_end - close_start == run_len {
                            span_end = Some(close_end);
                            break;
                        }
                        scan = close_end;
                    }
                    cursor = span_end.unwrap_or(run_end);
                    continue;
                }
            }
            let Some(link) = link_at else {
                break;
            };
            let dest_start = link + 2;
            let Some(close_rel) = line[dest_start..].find(')') else {
                break;
            };
            let dest_end = dest_start + close_rel;
            let destination = parse_link_destination(&line[dest_start..dest_end]);
            let fragment = destination
                .split_once('#')
                .and_then(|(_, f)| (!f.is_empty()).then(|| percent_decode(f)));
            links.push((destination, fragment, index + 1));
            cursor = dest_end + 1;
        }
    }
    links
}

fn extract_markdown_relative_links(content: &str) -> Vec<(String, usize)> {
    extract_markdown_link_destinations(content)
        .into_iter()
        .filter_map(|(d, _, l)| relative_markdown_target(&d).map(|t| (t, l)))
        .collect()
}

fn heading_slugs(content: &str) -> HashSet<String> {
    let stripped = strip_html_comments(content);
    let (mut slugs, mut in_fence) = (HashSet::new(), false);
    for line in stripped.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let Some(h) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let heading = h.trim_start_matches('#').trim();
        let mut slug: String = heading
            .chars()
            .flat_map(|c| c.to_lowercase())
            .map(|c| if c == ' ' { '-' } else { c })
            .filter(|&c| c.is_alphanumeric() || c == '_' || c == '-')
            .collect();
        let (base, mut n) = (slug.clone(), 0);
        while slugs.contains(&slug) {
            n += 1;
            slug = format!("{base}-{n}");
        }
        slugs.insert(slug);
    }
    slugs
}
fn extract_repo_path_candidates(content: &str) -> Vec<(String, usize)> {
    let stripped = strip_html_comments(content);
    let mut out = Vec::new();
    for (index, line) in stripped.lines().enumerate() {
        for t in
            line.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.')))
        {
            let t = t.trim_end_matches('.');
            if ["momoji", "xtask", "docs", ".github"]
                .contains(&t.split('/').next().unwrap_or_default())
            {
                out.push((t.to_string(), index + 1));
            }
        }
    }
    out
}
fn broken_ref(file: &Path, line: usize, kind: &str, what: &str, resolved: &Path) -> String {
    let mut s = file.display().to_string();
    s.push_str(&format!(
        ":{line}: broken {kind} `{what}` ({})",
        resolved.display()
    ));
    s
}
#[test]
fn markdown_links_fragments_and_paths_resolve() {
    let root = workspace_root();
    let (files, _) = collect_workspace_files(&root);
    let (mut violations, mut scanned) = (Vec::new(), 0);
    for file in files.iter().filter(|f| {
        f.file_name()
            .is_some_and(|n| n == "AGENTS.md" || n == "README.md")
            || (f.starts_with(root.join("docs")) && f.extension().is_some_and(|e| e == "md"))
    }) {
        scanned += 1;
        let content = match fs::read_to_string(file) {
            Ok(c) => c,
            Err(e) => panic!("cannot read {}: {e}", file.display()),
        };
        let Some(dir) = file.parent() else { continue };
        for (destination, fragment, line_no) in extract_markdown_link_destinations(&content) {
            if let Some(target) = relative_markdown_target(&destination) {
                let resolved = dir.join(&target);
                if !resolved.exists() {
                    violations.push(broken_ref(file, line_no, "link", &target, &resolved));
                }
            }
            let Some(fragment) = fragment else { continue };
            let tf = match destination.split('#').next() {
                Some("") | None => file.clone(),
                Some(p) => dir.join(percent_decode(p)),
            };
            if !tf.exists() || !tf.extension().is_some_and(|e| e == "md") {
                continue;
            }
            let slugs = fs::read_to_string(&tf)
                .map(|c| heading_slugs(&c))
                .unwrap_or_default();
            if !slugs.contains(&fragment) {
                violations.push(broken_ref(file, line_no, "anchor", &fragment, &tf));
            }
        }
        for (token, line_no) in extract_repo_path_candidates(&content) {
            let resolved = root.join(&token);
            if !resolved.exists() {
                violations.push(broken_ref(file, line_no, "repo path", &token, &resolved));
            }
        }
    }
    assert!(scanned > 0, "no scanned Markdown files found");
    assert_no_violations("Markdown links, fragments, and repo paths", &violations);
}

#[test]
fn ci_triggers_for_documentation_and_llm_context_changes() {
    let workflow = read_text_file(&workspace_root().join(".github/workflows/build-kobo.yml"));
    let (push, after_push) = workflow
        .split_once("  push:\n")
        .and_then(|(_, tail)| tail.split_once("  pull_request:\n"))
        .expect("workflow must contain push and pull_request triggers");
    let (pull_request, _) = after_push
        .split_once("  workflow_dispatch:")
        .expect("workflow must contain workflow_dispatch after pull_request");

    for (event, paths) in [("push", push), ("pull_request", pull_request)] {
        for required in ["README.md", "AGENTS.md", "docs/**", "pack_for_llm.py"] {
            let entry = format!("- \"{required}\"");
            assert!(
                paths.lines().any(|line| line.trim() == entry.as_str()),
                "{event} path filters must include `{required}`"
            );
        }
        assert!(
            !paths
                .lines()
                .any(|line| line.trim() == "- \"!**/AGENTS.md\""),
            "{event} path filters must not exclude the root AGENTS.md"
        );
    }
}

#[test]
fn kobo_launch_chains_gate_takeover_on_required_assets() {
    let root = workspace_root();
    let config = read_text_file(&root.join("momoji/scripts/nickelmenu_config"));
    let normal = config
        .split_once("menu_item :main :Momoji :")
        .and_then(|(_, tail)| tail.split_once("\nmenu_item :main :"))
        .expect("Momoji menu chain must exist")
        .0;
    let debug = config
        .split_once("menu_item :main :Momoji Debug :")
        .and_then(|(_, tail)| tail.split_once("\nmenu_item :main :"))
        .expect("Momoji Debug menu chain must exist")
        .0;

    for (name, section) in [("Momoji", normal), ("Momoji Debug", debug)] {
        let preflight = section
            .find("cmd_output :9000:quiet:/bin/sh /mnt/onboard/.adds/momoji/start_momoji.sh --check-assets")
            .unwrap_or_else(|| panic!("{name} must start with quiet asset preflight"));
        let launch = section
            .find("chain_success :cmd_spawn")
            .unwrap_or_else(|| panic!("{name} must spawn its launcher only after preflight"));
        let help = section
            .find("chain_failure :cmd_output :9000:/bin/sh /mnt/onboard/.adds/momoji/start_momoji.sh --show-asset-help")
            .unwrap_or_else(|| panic!("{name} must show asset help on failure"));
        assert!(preflight < launch && launch < help, "{name} chain order");
    }
    assert!(
        debug.contains("start_momoji.sh --debug"),
        "Momoji Debug must invoke start_momoji.sh --debug"
    );

    let start = read_text_file(&root.join("momoji/scripts/start_momoji.sh"));
    let debug_mode = start
        .find("--debug)")
        .expect("start_momoji.sh must support --debug");
    let direct_guard = start
        .find("if ! check_assets; then")
        .expect("direct launcher must repeat preflight");
    let wifi_shutdown = start
        .find("\ndisable_wifi\n")
        .expect("launcher Wi-Fi shutdown call must exist");
    let nickel_stop = start
        .find("\nstop_native\n")
        .expect("launcher Nickel stop call must exist");
    let reboot_trap = start
        .find("trap 'APP_RC=$?; finish' EXIT")
        .expect("launcher reboot trap must exist");
    assert!(debug_mode < direct_guard);
    assert!(direct_guard < wifi_shutdown && direct_guard < nickel_stop);
    assert!(direct_guard < reboot_trap);
    assert!(
        start.contains("count_live_procs wmt_launcher"),
        "start_momoji.sh must guard /dev/wmtWifi against duplicate wmt_launcher"
    );
    for required in [
        "momoji-release",
        "momoji-update",
        ".adds/momoji/drafts/",
        ".adds/momoji/dict/user_dict.tsv",
        ".adds/momoji/dict/learned_freq.tsv",
        ".adds/momoji/dict/learned_bigram.tsv",
    ] {
        assert!(
            start.contains(required),
            "asset help must contain {required}"
        );
    }

    let debug_script = read_text_file(&root.join("momoji/scripts/debug_momoji.sh"));
    assert!(
        debug_script.contains("exec /bin/sh \"$MOMOJI_DIR/start_momoji.sh\" --debug"),
        "debug_momoji.sh must delegate directly to start_momoji.sh --debug"
    );
    for forbidden in ["disable_wifi", "stop_native", "killall", "/dev/wmtWifi"] {
        assert!(
            !debug_script.contains(forbidden),
            "debug_momoji.sh shim must not duplicate takeover logic ({forbidden})"
        );
    }
}

#[test]
fn lib_rs_keeps_linux_only_compile_guard() {
    let content = fs::read_to_string(workspace_root().join("momoji/src/lib.rs"))
        .expect("momoji/src/lib.rs must be readable");
    assert!(
        content.contains("#[cfg(not(target_os = \"linux\"))]")
            && content.contains("compile_error!")
    );
}

// ---------------------------------------------------------------------------
// Rust source views: cfg(test) module masking + comment/string stripping
// ---------------------------------------------------------------------------

fn skip_whitespace(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

fn read_word(chars: &[char], start: usize) -> (String, usize) {
    let mut i = start;
    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
        i += 1;
    }
    (chars[start..i].iter().collect(), i)
}

#[derive(Debug, Clone, Copy)]
struct WordOccurrence {
    line: usize,
    char_index: usize,
}

fn find_word_occurrences(code: &str, word: &str) -> Vec<WordOccurrence> {
    let chars: Vec<char> = code.chars().collect();
    let mut occurrences = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            let (found, after) = read_word(&chars, i);
            if found == word {
                occurrences.push(WordOccurrence {
                    line,
                    char_index: start,
                });
            }
            i = after;
            continue;
        }
        i += 1;
    }
    occurrences
}

fn collect_src_rs_files(src_root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_rs_files(src_root, &mut files);
    files.sort();
    files
}

/// External unit-test modules keep their parent's privacy and module path,
/// but have no inline `#[cfg(test)] mod ... {}` body for `mask_test_code`
/// to remove. Recognize both `tests.rs` and `tests/` layouts explicitly so
/// non-production source rules treat them like the former inline modules.
fn is_dedicated_test_file(file: &Path, src_root: &Path) -> bool {
    file.strip_prefix(src_root).is_ok_and(|relative| {
        relative
            .components()
            .any(|part| part.as_os_str() == "tests")
    }) || file.file_name().is_some_and(|name| name == "tests.rs")
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let read_dir = fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read directory {}: {err}", dir.display()));
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in read_dir {
        let entry =
            entry.unwrap_or_else(|err| panic!("failed to read entry in {}: {err}", dir.display()));
        paths.push(entry.path());
    }
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

fn src_root_path() -> PathBuf {
    workspace_root().join("momoji").join("src")
}

// ---------------------------------------------------------------------------
// 5. No /var/log or /var/lib in non-test string literals
// ---------------------------------------------------------------------------

fn var_path_violations(source: &str) -> Vec<(usize, String)> {
    let (_, _, preserved) = mask_test_code(source);
    let mut violations = Vec::new();
    for needle in VAR_PATH_NEEDLES {
        let mut start = 0usize;
        while let Some(rel) = preserved[start..].find(needle) {
            let idx = start + rel;
            let line_no = preserved[..idx].matches('\n').count() + 1;
            violations.push((line_no, needle.to_string()));
            start = idx + needle.len();
        }
    }
    violations.sort();
    violations
}

#[test]
fn src_strings_do_not_reference_var_log_or_var_lib() {
    let src_root = src_root_path();
    let mut violations = Vec::new();
    for file in collect_src_rs_files(&src_root) {
        if is_dedicated_test_file(&file, &src_root) {
            continue;
        }
        let content = read_text_file(&file);
        for (line_no, needle) in var_path_violations(&content) {
            violations.push(format!(
                "{}:{line_no}: string literal references `{needle}`; \
                 transient data belongs in /tmp and persistent data under \
                 /mnt/onboard/.adds/momoji/",
                file.display()
            ));
        }
    }
    assert_no_violations("/var/log and /var/lib references", &violations);
}

// ---------------------------------------------------------------------------
// 6. Central MOMOJI_* environment-variable registry
// ---------------------------------------------------------------------------

fn env_literal_violations(
    source: &str,
    registered: &[&str],
    is_registry_file: bool,
) -> Vec<(usize, String)> {
    let (_, _, preserved) = mask_test_code(source);
    let mut violations = Vec::new();
    for (index, _) in preserved.match_indices("MOMOJI_") {
        let previous = preserved[..index].chars().next_back();
        if previous.is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
            continue;
        }
        let name: String = preserved[index..]
            .chars()
            .take_while(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || *ch == '_')
            .collect();
        let line_no = preserved[..index].matches('\n').count() + 1;
        if is_registry_file {
            if !registered.contains(&name.as_str()) {
                violations.push((
                    line_no,
                    format!("{name} is missing from sys_util::ENV_VAR_REGISTRY"),
                ));
            }
        } else {
            violations.push((
                line_no,
                format!(
                    "raw env name {name}; use a sys_util constant (new names must be added to ENV_VAR_REGISTRY and docs/environment.md)"
                ),
            ));
        }
    }
    violations
}

#[test]
fn env_names_use_registry_and_are_documented() {
    let root = workspace_root();
    let registry_path = root.join("momoji").join("src").join("sys_util.rs");
    let docs_path = root.join("docs").join("environment.md");
    let docs = read_text_file(&docs_path);
    let mut violations = Vec::new();
    let mut unique = HashSet::new();

    for name in ENV_VAR_REGISTRY {
        if !unique.insert(name) {
            violations.push(format!("duplicate ENV_VAR_REGISTRY entry `{name}`"));
        }
        if !docs.contains(&format!("`{name}`")) {
            violations.push(format!(
                "{}: registry entry `{name}` is not documented",
                docs_path.display()
            ));
        }
    }

    for src_root in [
        root.join("momoji").join("src"),
        root.join("xtask").join("src"),
    ] {
        for file in collect_src_rs_files(&src_root) {
            if is_dedicated_test_file(&file, &src_root) {
                continue;
            }
            let content = read_text_file(&file);
            for (line_no, message) in
                env_literal_violations(&content, ENV_VAR_REGISTRY, file == registry_path)
            {
                violations.push(format!("{}:{line_no}: {message}", file.display()));
            }
        }
    }

    assert_no_violations("environment-variable registry", &violations);
}

// ---------------------------------------------------------------------------
// 7. No blanket `allow` in non-test code
// ---------------------------------------------------------------------------

/// Whether the parenthesized list starting at `open_paren` (a `(` in
/// `chars`) contains a blanket item: a top-level comma-separated
/// entry that, ignoring all whitespace, is exactly `warnings` or
/// `clippy::all`. Pinpoint items (`dead_code`,
/// `clippy::too_many_arguments`, `clippy::alloy`, ...) never match.
fn allow_paren_list_is_blanket(chars: &[char], open_paren: usize) -> bool {
    fn item_is_blanket(item: &str) -> bool {
        let compact: String = item.chars().filter(|c| !c.is_whitespace()).collect();
        compact == "warnings" || compact == "clippy::all"
    }

    let mut depth = 0usize;
    let mut current = String::new();
    let mut i = open_paren;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '(' => {
                depth += 1;
                if depth > 1 {
                    current.push(c);
                }
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return item_is_blanket(&current);
                }
                current.push(c);
            }
            ',' if depth == 1 => {
                if item_is_blanket(&current) {
                    return true;
                }
                current.clear();
            }
            _ => {
                if depth >= 1 {
                    current.push(c);
                }
            }
        }
        i += 1;
    }
    false
}

/// Line numbers of blanket `allow` uses in the non-test view of
/// `source`: every inner `#![allow(...)]` (any item, whitespace
/// ignored) and every `allow(...)` list containing `warnings` or
/// `clippy::all` as a top-level item, whether written directly as
/// `#[allow(...)]` or nested in `#[cfg_attr(..., allow(...))]`.
/// Comments, string literals, and `#[cfg(test)]` modules are masked
/// out by `mask_test_code`, and an inner allow that is also blanket
/// is reported only once.
fn blanket_allow_violations(source: &str) -> Vec<usize> {
    let (_, stripped, _) = mask_test_code(source);
    let chars: Vec<char> = stripped.chars().collect();
    let mut flagged: Vec<(usize, usize)> = Vec::new();
    let mut flagged_allow_starts: HashSet<usize> = HashSet::new();

    for occ in find_word_occurrences(&stripped, "allow") {
        let open_paren = skip_whitespace(&chars, occ.char_index + "allow".len());
        if open_paren >= chars.len() || chars[open_paren] != '(' {
            continue;
        }
        if allow_paren_list_is_blanket(&chars, open_paren)
            && flagged_allow_starts.insert(occ.char_index)
        {
            flagged.push((occ.char_index, occ.line));
        }
    }

    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '#' {
            let mut j = skip_whitespace(&chars, i + 1);
            if j < chars.len() && chars[j] == '!' {
                j = skip_whitespace(&chars, j + 1);
                if j < chars.len() && chars[j] == '[' {
                    let allow_start = skip_whitespace(&chars, j + 1);
                    let (word, after) = read_word(&chars, allow_start);
                    if word == "allow" {
                        let open_paren = skip_whitespace(&chars, after);
                        if open_paren < chars.len()
                            && chars[open_paren] == '('
                            && flagged_allow_starts.insert(allow_start)
                        {
                            let line = chars[..i].iter().filter(|c| **c == '\n').count() + 1;
                            flagged.push((allow_start, line));
                        }
                    }
                }
            }
        }
        i += 1;
    }

    flagged.sort_by_key(|&(allow_start, _)| allow_start);
    flagged.into_iter().map(|(_, line)| line).collect()
}

#[test]
fn non_test_src_has_no_blanket_allow() {
    let src_root = src_root_path();
    let mut violations = Vec::new();
    for file in collect_src_rs_files(&src_root) {
        if is_dedicated_test_file(&file, &src_root) {
            continue;
        }
        let content = read_text_file(&file);
        for line_no in blanket_allow_violations(&content) {
            violations.push(format!(
                "{}:{line_no}: blanket `allow` is forbidden in non-test code \
                 (no inner `#![allow(...)]`, `allow(warnings)`, or \
                 `allow(clippy::all)`; use a pinpoint `#[allow(...)]` \
                 with a reason comment instead)",
                file.display()
            ));
        }
    }
    assert_no_violations("blanket allow", &violations);
}

// ---------------------------------------------------------------------------
// 12. Direct runtime file writes stay in designated paths
// ---------------------------------------------------------------------------

/// Lexical needles for direct file creation/write/sync operations in the
/// non-test view of a source file. This is a lexical guard (like the
/// blanket-allow scan): it cannot follow aliases, so it fences the normal
/// spelling of the APIs, not deliberate obfuscation.
const DIRECT_WRITE_NEEDLES: [&str; 7] = [
    "fs::write(",
    "File::create(",
    "File::options(",
    "OpenOptions::new(",
    "fs::rename(",
    ".sync_all(",
    ".sync_data(",
];

/// Designated direct-write sites, keyed by path relative to `momoji/src/`
/// with the exact needles each file may use. Reasons:
/// - `sys_util.rs`: the atomic-write helpers themselves (`File::create`
///   staging + file `sync_all` + `rename` + tolerant `sync_dir`).
/// - `writer/wal/storage.rs`: the append-only WAL / slab contract (in-place
///   frame writes with file sync, quarantine `rename`). Never route WAL
///   frames through whole-file atomic rewrites.
/// - `writer/wal/probe.rs`: the `--probe-wal` diagnostic writes under
///   `<drafts_dir>/.wal/.probe_tmp`.
/// - `writer/drafts/mod.rs`: `write_snapshot_to_disk`, the sole draft
///   write path (staging create + `sync_all` + `rename` + `sync_dir`).
/// - `writer/drafts/recovery.rs`: recovery adoption (`sync_all` of the
///   existing candidate file + `rename` onto the target + `sync_dir`).
/// - `main.rs`: `trim_tmp_log_if_needed` truncates the transient
///   `/tmp/momoji.log` in place (never persistent user data).
/// - `hardware.rs`: sysfs device writes only (frontlight registers,
///   `/sys/power/state`); `bluetooth/mtk/radio.rs`: `/dev/wmtWifi` and
///   `/proc/driver/wmt_dbg`; `display/fbdev/linux.rs`: `/dev/fb0`.
///
/// A new designated site requires a maintainer-approved allowlist entry
/// with its reason (root AGENTS.md §5) — never widen an entry silently.
const DIRECT_WRITE_ALLOWLIST: [(&str, &[&str]); 9] = [
    (
        "sys_util.rs",
        &["File::create(", "fs::rename(", ".sync_all("],
    ),
    (
        "writer/wal/storage.rs",
        &[
            "OpenOptions::new(",
            "fs::rename(",
            ".sync_all(",
            ".sync_data(",
        ],
    ),
    (
        "writer/wal/probe.rs",
        &[
            "File::create(",
            "OpenOptions::new(",
            "fs::rename(",
            ".sync_all(",
            ".sync_data(",
        ],
    ),
    (
        "writer/drafts/mod.rs",
        &["File::create(", "fs::rename(", ".sync_all("],
    ),
    (
        "writer/drafts/recovery.rs",
        &["OpenOptions::new(", "fs::rename(", ".sync_all("],
    ),
    ("main.rs", &["fs::write("]),
    ("hardware.rs", &["fs::write("]),
    ("bluetooth/mtk/radio.rs", &["fs::write("]),
    ("display/fbdev/linux.rs", &["OpenOptions::new("]),
];

/// `(line, needle)` occurrences of direct-write APIs in the non-test view
/// of `source` (comments, string literals, and `#[cfg(test)]` modules are
/// masked out). Matches must start at an identifier boundary, so
/// `std::fs::write(` counts but `myfs::write(` does not.
fn direct_write_violations(source: &str) -> Vec<(usize, String)> {
    let (_, stripped, _) = mask_test_code(source);
    let mut violations = Vec::new();
    for needle in DIRECT_WRITE_NEEDLES {
        for (index, _) in stripped.match_indices(needle) {
            if needle
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                && stripped[..index]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                continue;
            }
            let line_no = stripped[..index].matches('\n').count() + 1;
            violations.push((line_no, needle.to_string()));
        }
    }
    violations.sort();
    violations
}

#[test]
fn runtime_src_direct_writes_stay_in_allowlisted_paths() {
    let src_root = src_root_path();
    let allowlist: HashMap<&str, &[&str]> = DIRECT_WRITE_ALLOWLIST.iter().copied().collect();
    let mut violations = Vec::new();
    let mut seen_patterns: HashSet<(String, String)> = HashSet::new();

    for file in collect_src_rs_files(&src_root) {
        if is_dedicated_test_file(&file, &src_root) {
            continue;
        }
        let relative = file
            .strip_prefix(&src_root)
            .unwrap_or_else(|_| panic!("{} is outside {}", file.display(), src_root.display()));
        let relative_key = relative
            .components()
            .filter_map(|component| match component {
                Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        let content = read_text_file(&file);
        let occurrences = direct_write_violations(&content);
        match allowlist.get(relative_key.as_str()) {
            Some(allowed) => {
                for (line_no, needle) in occurrences {
                    if allowed.contains(&needle.as_str()) {
                        seen_patterns.insert((relative_key.clone(), needle.clone()));
                    } else {
                        violations.push(format!(
                            "{}:{line_no}: direct write `{needle}` is outside the designated \
                             subset for this allowlisted file; persistent writes go through \
                             `sys_util` atomic helpers (see DIRECT_WRITE_ALLOWLIST)",
                            file.display()
                        ));
                    }
                }
            }
            None => {
                for (line_no, needle) in occurrences {
                    violations.push(format!(
                        "{}:{line_no}: direct write `{needle}` outside `sys_util` atomic \
                         helpers and the designated WAL / sole-draft-write / recovery / \
                         device-node paths; use `write_atomic_with`/`write_atomic_bytes` \
                         + `sync_dir`, or propose an allowlist change with a reason \
                         (root AGENTS.md §5)",
                        file.display()
                    ));
                }
            }
        }
    }

    // Stale allowlist entries fail too: each listed path must exist and
    // each listed needle must still occur there, so the list cannot drift
    // into a blanket exemption for future code.
    for (relative_key, allowed) in &allowlist {
        let path = src_root.join(relative_key);
        if !path.is_file() {
            violations.push(format!(
                "direct-write allowlist entry `{relative_key}` has no file at {}",
                path.display()
            ));
            continue;
        }
        for needle in *allowed {
            if !seen_patterns.contains(&((*relative_key).to_string(), (*needle).to_string())) {
                violations.push(format!(
                    "direct-write allowlist entry `{relative_key}` lists `{needle}` \
                     but it no longer occurs there (stale entry; remove it)"
                ));
            }
        }
    }

    assert_no_violations("direct runtime writes", &violations);
}

// ---------------------------------------------------------------------------
// 11. Root AGENTS.md size budget
// ---------------------------------------------------------------------------

/// Root `AGENTS.md` is loaded into every AI session, so it is capped to keep
/// cross-module red lines from being diluted by module-specific detail.
/// Raising this value is a maintainer decision (root `AGENTS.md` §6).
const ROOT_AGENTS_MD_MAX_BYTES: usize = 8192;

#[test]
fn root_agents_md_within_size_budget() {
    let path = workspace_root().join("AGENTS.md");
    let len = read_text_file(&path).len();
    assert!(
        len <= ROOT_AGENTS_MD_MAX_BYTES,
        "{} is {len} bytes, over the {ROOT_AGENTS_MD_MAX_BYTES}-byte budget. \
         Do not raise the budget to make this pass: move module-specific or \
         test-enforced detail to its single home (module AGENTS.md, a doc comment \
         at the point of use, or a test assertion message) per root AGENTS.md §6.",
        path.display()
    );
}

// ---------------------------------------------------------------------------
// 13. Non-test product-line ratchet
// ---------------------------------------------------------------------------

const MOMOJI_MAX_PRODUCT_LINES: usize = 600;
const XTASK_MAX_PRODUCT_LINES: usize = 700;

/// Legacy oversized production files under `momoji/src/` (path relative to
/// `momoji/src/` -> maximum allowed non-test product lines). Entries may only
/// shrink and must be removed once a file drops to or below 600 product lines.
const LEGACY_MAX_LINES_MOMOJI: [(&str, usize); 17] = [
    ("app/display.rs", 1083),
    ("app/keyboard.rs", 802),
    ("app/menu.rs", 762),
    ("app/persistence.rs", 1247),
    ("app/workspace.rs", 1427),
    ("bluetooth/agent.rs", 1451),
    ("bluetooth/mtk/adapter.rs", 671),
    ("bluetooth/mtk/connect.rs", 766),
    ("bluetooth/service.rs", 1002),
    ("hardware.rs", 1146),
    ("ime/controller.rs", 1119),
    // Static homophone table; locked here until Phase 4 lexicon extraction.
    ("ime/homophone_notes.rs", 848),
    ("ime/user_dict.rs", 943),
    ("input/watcher.rs", 661),
    ("main.rs", 951),
    ("render/font.rs", 755),
    ("sys_util.rs", 869),
];

/// Legacy oversized production files under `xtask/src/` (path relative to
/// `xtask/src/` -> maximum allowed non-test product lines).
const LEGACY_MAX_LINES_XTASK: [(&str, usize); 3] = [
    ("ime_eval.rs", 1642),
    ("sim/harness.rs", 1116),
    ("sim/replay.rs", 1190),
];

fn relative_unix_key(file: &Path, root: &Path) -> String {
    let relative = file
        .strip_prefix(root)
        .unwrap_or_else(|_| panic!("{} is outside {}", file.display(), root.display()));
    relative_path_components(relative).join("/")
}

fn check_product_line_ratchet(
    src_root: &Path,
    default_limit: usize,
    legacy: &[(&str, usize)],
) -> Vec<String> {
    let legacy_map: HashMap<&str, usize> = legacy.iter().copied().collect();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut violations = Vec::new();

    for file in collect_src_rs_files(src_root) {
        if is_dedicated_test_file(&file, src_root) {
            continue;
        }
        let key = relative_unix_key(&file, src_root);
        let prod_lines = count_product_lines(&read_text_file(&file));
        seen.insert(key.clone(), prod_lines);
        let cap = legacy_map
            .get(key.as_str())
            .copied()
            .unwrap_or(default_limit);
        if prod_lines > cap {
            violations.push(format!(
                "{}: {prod_lines} product lines exceeds cap {cap} (default {default_limit}) — \
                 應拆分為子模組，勿繼續往單檔疊加職責 \
                 (split into submodules instead of stacking responsibilities onto one file; \
                 see docs/refactor-roadmap.md)",
                file.display()
            ));
        }
    }

    for &(key, legacy_cap) in legacy {
        match seen.get(key) {
            None => violations.push(format!(
                "LEGACY_MAX_LINES entry `{key}` (cap {legacy_cap}) has no matching non-test file \
                 under {} (stale entry; remove it)",
                src_root.display()
            )),
            Some(&prod_lines) if prod_lines <= default_limit => violations.push(format!(
                "LEGACY_MAX_LINES entry `{key}` (cap {legacy_cap}) is now {prod_lines} <= \
                 {default_limit} product lines (stale entry; remove it to lock in the improvement)"
            )),
            Some(_) => {}
        }
    }

    violations.sort();
    violations
}

#[test]
fn product_file_line_counts_stay_within_ratchet() {
    let root = workspace_root();
    let mut violations = check_product_line_ratchet(
        &root.join("momoji").join("src"),
        MOMOJI_MAX_PRODUCT_LINES,
        &LEGACY_MAX_LINES_MOMOJI,
    );
    violations.extend(check_product_line_ratchet(
        &root.join("xtask").join("src"),
        XTASK_MAX_PRODUCT_LINES,
        &LEGACY_MAX_LINES_XTASK,
    ));
    assert_no_violations("product-line ratchet", &violations);
}

// ---------------------------------------------------------------------------
// 14. `clippy::too_many_arguments` ratchet
// ---------------------------------------------------------------------------

/// Non-test `momoji/src/` `clippy::too_many_arguments` allow/expect count.
/// Note: `display/mod.rs:60` sits inside `#[cfg(test)] impl DisplayBackend for
/// NullDisplay` and is excluded by item-level `mask_test_code`, leaving 11
/// non-test production sites (down from 14 after Phase 3A replaced
/// `move_cursor_horizontal`'s loose parameters with `HorizontalCursorMoveArgs`
/// and Phase 3B replaced `wal::write_slab_frame` / `append_wal_frame` loose
/// parameters with `*Args` structs).
const MAX_TOO_MANY_ARGUMENTS_MOMOJI: usize = 11;

const TOO_MANY_ARGUMENTS_ALLOWLIST: [(&str, usize); 8] = [
    ("app/mod.rs", 1),
    ("display/fbdev/linux.rs", 1),
    ("display/mod.rs", 2),
    ("hardware.rs", 1),
    ("input/watcher.rs", 1),
    ("render/canvas.rs", 1),
    ("render/font.rs", 3),
    ("writer/drafts/recovery.rs", 1),
];

fn paren_list_has_lint(chars: &[char], open_paren: usize, target_compact: &str) -> bool {
    let is_target = |item: &str| {
        let compact: String = item.chars().filter(|c| !c.is_whitespace()).collect();
        compact == target_compact
    };
    let mut depth = 0usize;
    let mut current = String::new();
    let mut i = open_paren;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '(' => {
                depth += 1;
                if depth > 1 {
                    current.push(c);
                }
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return is_target(&current);
                }
                current.push(c);
            }
            ',' if depth == 1 => {
                if is_target(&current) {
                    return true;
                }
                current.clear();
            }
            _ => {
                if depth >= 1 {
                    current.push(c);
                }
            }
        }
        i += 1;
    }
    false
}

/// Line numbers of non-test `allow(...)` / `expect(...)` lists containing
/// `clippy::too_many_arguments` (handles multi-item lists, whitespace, and
/// `cfg_attr(..., allow(...))`; ignores comments, strings, and `#[cfg(test)]`).
fn too_many_arguments_allow_lines(source: &str) -> Vec<usize> {
    let (_, stripped, _) = mask_test_code(source);
    let chars: Vec<char> = stripped.chars().collect();
    let mut lines = Vec::new();
    for attr in ["allow", "expect"] {
        for occ in find_word_occurrences(&stripped, attr) {
            let open_paren = skip_whitespace(&chars, occ.char_index + attr.len());
            if open_paren < chars.len()
                && chars[open_paren] == '('
                && paren_list_has_lint(&chars, open_paren, "clippy::too_many_arguments")
            {
                lines.push(occ.line);
            }
        }
    }
    lines.sort();
    lines
}

#[test]
fn too_many_arguments_allows_stay_within_ratchet() {
    let src_root = src_root_path();
    let allowlist: HashMap<&str, usize> = TOO_MANY_ARGUMENTS_ALLOWLIST.iter().copied().collect();
    let allowlist_sum: usize = allowlist.values().sum();
    assert_eq!(
        allowlist_sum, MAX_TOO_MANY_ARGUMENTS_MOMOJI,
        "TOO_MANY_ARGUMENTS_ALLOWLIST sum ({allowlist_sum}) must match MAX_TOO_MANY_ARGUMENTS_MOMOJI ({MAX_TOO_MANY_ARGUMENTS_MOMOJI})"
    );

    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut total = 0usize;
    let mut violations = Vec::new();

    for file in collect_src_rs_files(&src_root) {
        if is_dedicated_test_file(&file, &src_root) {
            continue;
        }
        let key = relative_unix_key(&file, &src_root);
        let hits = too_many_arguments_allow_lines(&read_text_file(&file));
        let count = hits.len();
        if count > 0 {
            seen.insert(key.clone(), count);
            total += count;
        }
        let cap = allowlist.get(key.as_str()).copied().unwrap_or(0);
        if count > cap {
            violations.push(format!(
                "{}: found {count} `clippy::too_many_arguments` allow/expect attribute(s) \
                 at lines {hits:?}, over ratchet cap {cap}; bundle parameters into a struct \
                 instead of adding a new suppression (see docs/refactor-roadmap.md)",
                file.display()
            ));
        }
    }

    if total > MAX_TOO_MANY_ARGUMENTS_MOMOJI {
        violations.push(format!(
            "total non-test `clippy::too_many_arguments` count is {total}, over cap {MAX_TOO_MANY_ARGUMENTS_MOMOJI}"
        ));
    }

    for &(key, cap) in &TOO_MANY_ARGUMENTS_ALLOWLIST {
        match seen.get(key) {
            None => violations.push(format!(
                "TOO_MANY_ARGUMENTS_ALLOWLIST entry `{key}` (cap {cap}) has 0 occurrences or missing file (stale entry; remove it and lower MAX_TOO_MANY_ARGUMENTS_MOMOJI)"
            )),
            Some(&count) if count < cap => violations.push(format!(
                "TOO_MANY_ARGUMENTS_ALLOWLIST entry `{key}` dropped from {cap} to {count} (tighten the ratchet and lower MAX_TOO_MANY_ARGUMENTS_MOMOJI)"
            )),
            Some(_) => {}
        }
    }

    violations.sort();
    assert_no_violations("clippy::too_many_arguments ratchet", &violations);
}

// ---------------------------------------------------------------------------
// 15. Mutable global / thread-local state ban in pure and view layers
// ---------------------------------------------------------------------------

const STATE_FREE_TOP_MODULES: [&str; 4] = ["kernel", "sys_util", "ui", "writer"];

/// Zero exemptions: `PERF_BODY_RENDER` was removed in Phase 2 (`docs/refactor-roadmap.md`).
const MUTABLE_GLOBAL_STATE_ALLOWLIST: [(&str, usize); 0] = [];

const INTERIOR_MUTABILITY_TYPES: [&str; 17] = [
    "Cell",
    "RefCell",
    "UnsafeCell",
    "Mutex",
    "RwLock",
    "AtomicBool",
    "AtomicI8",
    "AtomicI16",
    "AtomicI32",
    "AtomicI64",
    "AtomicIsize",
    "AtomicU8",
    "AtomicU16",
    "AtomicU32",
    "AtomicU64",
    "AtomicUsize",
    "AtomicPtr",
];

fn match_macro_delim(chars: &[char], start: usize) -> Option<usize> {
    let close = match chars.get(start)? {
        '{' => '}',
        '(' => ')',
        '[' => ']',
        _ => return None,
    };
    let open = chars[start];
    let mut depth = 0usize;
    let mut i = start;
    while i < chars.len() {
        if chars[i] == open {
            depth += 1;
        } else if chars[i] == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

fn line_number_at(chars: &[char], idx: usize) -> usize {
    chars[..idx.min(chars.len())]
        .iter()
        .filter(|&&c| c == '\n')
        .count()
        + 1
}

/// Flags `thread_local!`, `static mut`, and `static` items whose type mentions
/// an interior-mutability primitive. Read-only `OnceLock<T>` (where `T` holds
/// no interior mutability) and `'static` lifetimes are permitted.
fn mutable_global_state_violations(source: &str) -> Vec<(usize, String)> {
    let (_, stripped, _) = mask_test_code(source);
    let chars: Vec<char> = stripped.chars().collect();
    let len = chars.len();
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut violations = Vec::new();
    let mut i = 0usize;

    while i < len {
        let prev = (i > 0).then(|| chars[i - 1]);
        if prev.is_some_and(is_ident) || prev == Some('\'') {
            i += 1;
            continue;
        }
        if !(chars[i].is_ascii_alphabetic() || chars[i] == '_') {
            i += 1;
            continue;
        }
        let start = i;
        let (word, after) = read_word(&chars, i);

        if word == "thread_local" {
            let bang = skip_whitespace(&chars, after);
            if chars.get(bang) == Some(&'!') {
                violations.push((line_number_at(&chars, start), "thread_local!".to_string()));
                let body = skip_whitespace(&chars, bang + 1);
                i = match_macro_delim(&chars, body).unwrap_or(bang + 1);
                continue;
            }
        } else if word == "static" {
            let next_pos = skip_whitespace(&chars, after);
            let (next_word, after_next) = read_word(&chars, next_pos);
            if next_word == "mut" {
                violations.push((line_number_at(&chars, start), "static mut".to_string()));
                i = after_next;
                continue;
            }
            if !next_word.is_empty() {
                let colon = skip_whitespace(&chars, after_next);
                if chars.get(colon) == Some(&':') {
                    let mut k = colon + 1;
                    let (mut pd, mut bd, mut cd) = (0usize, 0usize, 0usize);
                    while k < len {
                        match chars[k] {
                            '(' => pd += 1,
                            ')' => pd = pd.saturating_sub(1),
                            '[' => bd += 1,
                            ']' => bd = bd.saturating_sub(1),
                            '{' => cd += 1,
                            '}' if pd == 0 && bd == 0 && cd == 0 => break,
                            '}' => cd = cd.saturating_sub(1),
                            '=' | ';' if pd == 0 && bd == 0 && cd == 0 => break,
                            c if c.is_ascii_alphabetic() || c == '_' => {
                                let (ty_word, ty_after) = read_word(&chars, k);
                                if INTERIOR_MUTABILITY_TYPES.contains(&ty_word.as_str()) {
                                    violations.push((
                                        line_number_at(&chars, start),
                                        format!("static with interior mutability ({ty_word})"),
                                    ));
                                    break;
                                }
                                k = ty_after;
                                continue;
                            }
                            _ => {}
                        }
                        k += 1;
                    }
                    i = k.max(after);
                    continue;
                }
            }
        }
        i = after.max(start + 1);
    }

    violations
}

fn top_level_module_name(relative_key: &str) -> &str {
    let first = relative_key.split('/').next().unwrap_or(relative_key);
    first.strip_suffix(".rs").unwrap_or(first)
}

#[test]
fn pure_and_view_layers_ban_mutable_global_state() {
    let src_root = src_root_path();
    let allowlist: HashMap<&str, usize> = MUTABLE_GLOBAL_STATE_ALLOWLIST.iter().copied().collect();
    let mut scanned_modules = HashSet::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut violations = Vec::new();

    for file in collect_src_rs_files(&src_root) {
        if is_dedicated_test_file(&file, &src_root) {
            continue;
        }
        let key = relative_unix_key(&file, &src_root);
        let module = top_level_module_name(&key);
        if !STATE_FREE_TOP_MODULES.contains(&module) {
            continue;
        }
        scanned_modules.insert(module.to_string());
        let found = mutable_global_state_violations(&read_text_file(&file));
        let count = found.len();
        if count > 0 {
            seen.insert(key.clone(), count);
        }
        let cap = allowlist.get(key.as_str()).copied().unwrap_or(0);
        if count > cap {
            violations.push(format!(
                "{}: found {count} mutable global / thread-local state item(s) {found:?} \
                 (cap {cap}); keep `kernel/`, `sys_util/`, `ui/`, and `writer/` free of mutable \
                 globals (read-only `OnceLock<T>` is allowed; see docs/refactor-roadmap.md)",
                file.display()
            ));
        }
    }

    for required in ["kernel", "sys_util", "ui", "writer"] {
        assert!(
            scanned_modules.contains(required),
            "expected state-free module `{required}` to be scanned"
        );
    }

    for &(key, cap) in &MUTABLE_GLOBAL_STATE_ALLOWLIST {
        match seen.get(key) {
            None => violations.push(format!(
                "MUTABLE_GLOBAL_STATE_ALLOWLIST entry `{key}` (cap {cap}) no longer has any \
                 violations (stale entry; remove it)"
            )),
            Some(&count) if count < cap => violations.push(format!(
                "MUTABLE_GLOBAL_STATE_ALLOWLIST entry `{key}` dropped from {cap} to {count} \
                 (tighten or remove it)"
            )),
            Some(_) => {}
        }
    }

    violations.sort();
    assert_no_violations("mutable global state ban", &violations);
}

// ---------------------------------------------------------------------------
// 16. Pure view layer (`ui/`) forbids `&mut` business/cache/viewport refs
// ---------------------------------------------------------------------------

const FORBIDDEN_UI_MUT_TYPES: [&str; 5] = [
    "WriterViewport",
    "PaneLayoutCache",
    "WriterDocumentBuffer",
    "JapaneseImeController",
    "DraftRepository",
];

/// Scans non-test code under `momoji/src/ui/` for `&mut` (or `&'a mut`)
/// references targeting any type in `FORBIDDEN_UI_MUT_TYPES` (including
/// module-qualified paths such as `crate::writer::PaneLayoutCache`).
fn ui_forbidden_mut_ref_violations(source: &str) -> Vec<(usize, String)> {
    let (_, stripped, _) = mask_test_code(source);
    let chars: Vec<char> = stripped.chars().collect();
    let len = chars.len();
    let mut violations = Vec::new();
    let mut i = 0usize;

    while i < len {
        if chars[i] != '&' {
            i += 1;
            continue;
        }
        let amp_pos = i;
        let mut k = skip_whitespace(&chars, i + 1);
        // Optional lifetime: `&'a mut ...`
        if chars.get(k) == Some(&'\'') {
            k += 1;
            let (_, after_lt) = read_word(&chars, k);
            k = skip_whitespace(&chars, after_lt);
        }
        let (mut_word, after_mut) = read_word(&chars, k);
        if mut_word != "mut" {
            i += 1;
            continue;
        }
        let mut p = skip_whitespace(&chars, after_mut);
        let mut last_seg = String::new();
        loop {
            let (seg, after_seg) = read_word(&chars, p);
            if seg.is_empty() {
                break;
            }
            last_seg = seg;
            let next = skip_whitespace(&chars, after_seg);
            if chars.get(next) == Some(&':') && chars.get(next + 1) == Some(&':') {
                p = skip_whitespace(&chars, next + 2);
                continue;
            }
            p = after_seg;
            break;
        }
        if FORBIDDEN_UI_MUT_TYPES.contains(&last_seg.as_str()) {
            violations.push((line_number_at(&chars, amp_pos), format!("&mut {last_seg}")));
        }
        i = p.max(amp_pos + 1);
    }

    violations
}

#[test]
fn ui_layer_forbids_mutable_business_or_cache_refs() {
    let src_root = src_root_path();
    let ui_root = src_root.join("ui");
    assert!(
        ui_root.is_dir(),
        "ui directory missing: {}",
        ui_root.display()
    );
    let mut violations = Vec::new();
    let mut scanned = 0usize;
    for file in collect_src_rs_files(&ui_root) {
        if is_dedicated_test_file(&file, &src_root) {
            continue;
        }
        scanned += 1;
        let found = ui_forbidden_mut_ref_violations(&read_text_file(&file));
        for (line, hit) in found {
            violations.push(format!(
                "{}:{line} forbids `{hit}` inside `ui/`; pass immutable `&` snapshots prepared in `writer/viewport` + `app/frame_prep.rs` (docs/refactor-roadmap.md)",
                file.display()
            ));
        }
    }
    assert!(
        scanned > 0,
        "expected non-test files under {}",
        ui_root.display()
    );
    violations.sort();
    assert_no_violations("ui read-only reference guard", &violations);
}

// ---------------------------------------------------------------------------
// Parser unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod parser_tests {
    use std::path::{Path, PathBuf};

    use super::{
        blanket_allow_violations, case_collision_violations, check_product_line_ratchet,
        direct_dependency_violations, direct_write_violations, env_literal_violations,
        extract_markdown_relative_links, filename_violation_reasons, find_word_occurrences,
        heading_slugs, is_dedicated_test_file, is_reserved_device_name,
        mutable_global_state_violations, parse_toml_section_entries, relative_markdown_target,
        relative_path_components, relative_path_name_violations, strip_html_comments,
        text_hygiene_violations, too_many_arguments_allow_lines, toolchain_violations,
        ui_forbidden_mut_ref_violations, var_path_violations, zbus_violations, HashSet,
    };

    #[test]
    fn direct_dependencies_allowlist_ignores_dev_and_build_sections() {
        let toml = "\
[package]\nname = \"momoji\"\n\n[dependencies]\nlibc = \"0.2\"\nswash = \"0.2\"\nunicode-segmentation = \"1\"\nzbus = { version = \"5\", default-features = false, features = [\"async-io\", \"blocking-api\"] }\n\n[dev-dependencies]\ntokio = \"1\"\n\n[build-dependencies]\nserde = \"1\"\n";
        let entries = parse_toml_section_entries(toml, "dependencies");
        let names: HashSet<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            HashSet::from(["libc", "swash", "unicode-segmentation", "zbus"])
        );
        assert!(direct_dependency_violations(&entries).is_empty());
        assert!(zbus_violations(&entries).is_empty());
    }

    #[test]
    fn direct_dependencies_flag_extra_crates() {
        let toml = "[dependencies]\nlibc = \"0.2\"\nopenssl-sys = \"0.9\"\nanyhow = \"1\"\n";
        let entries = parse_toml_section_entries(toml, "dependencies");
        let violations = direct_dependency_violations(&entries);
        assert_eq!(violations.len(), 2);
        assert!(violations.iter().any(|v| v.contains("openssl-sys")));
        assert!(violations.iter().any(|v| v.contains("anyhow")));
    }

    #[test]
    fn zbus_checks_require_default_features_false_and_both_features() {
        let parse = |value: &str| {
            let toml = format!("[dependencies]\nzbus = {value}\n");
            parse_toml_section_entries(&toml, "dependencies")
        };
        assert!(zbus_violations(&parse(
            "{ version = \"5\", default-features = false, features = [\"async-io\", \"blocking-api\"] }"
        ))
        .is_empty());
        // Missing a required feature.
        assert!(zbus_violations(&parse(
            "{ version = \"5\", default-features = false, features = [\"async-io\"] }"
        ))
        .iter()
        .any(|v| v.contains("blocking-api")));
        // Default features re-enabled (would pull in tokio).
        assert!(
            zbus_violations(&parse(
                "{ version = \"5\", default-features = true, features = [\"async-io\", \"blocking-api\"] }"
            ))
            .iter()
            .any(|v| v.contains("default-features"))
        );
        // Bare version string cannot prove the required configuration.
        assert!(!zbus_violations(&parse("\"5\"")).is_empty());
        // Missing zbus entirely.
        assert!(zbus_violations(&parse_toml_section_entries(
            "[dependencies]\nlibc = \"0.2\"\n",
            "dependencies"
        ))
        .iter()
        .any(|v| v.contains("no `zbus`")));
        // Multi-line inline table is accumulated correctly.
        let multiline = "[dependencies]\nzbus = {\n    version = \"5\",\n    default-features = false,\n    features = [\"async-io\", \"blocking-api\"],\n}\nlibc = \"0.2\"\n";
        let entries = parse_toml_section_entries(multiline, "dependencies");
        assert_eq!(entries.len(), 2);
        assert!(zbus_violations(&entries).is_empty());
    }

    #[test]
    fn runtime_dependencies_cover_subtables_and_target_sections() {
        let toml = r#"
[dependencies]
libc = "0.2"

[dependencies.rand]
version = "0.8"

[dependencies.zbus]
version = "5"
default-features = false
features = ["async-io", "blocking-api"]

[target.'cfg(target_os = "linux")'.dependencies]
openssl-sys = "0.9"

[target.'cfg(unix)'.dependencies.openssl-sys]
version = "0.9"

[target.'cfg(unix)'.dev-dependencies]
tokio = "1"

[target.'cfg(unix)'.build-dependencies]
serde = "1"

[dev-dependencies]
anyhow = "1"

[build-dependencies]
clap = "4"
"#;
        let entries = parse_toml_section_entries(toml, "dependencies");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["libc", "rand", "zbus", "openssl-sys", "openssl-sys"]
        );
        // Subtable and target-specific additions are flagged...
        let violations = direct_dependency_violations(&entries);
        assert!(
            violations.iter().any(|v| v.contains("`rand`")),
            "{violations:?}"
        );
        assert_eq!(
            violations
                .iter()
                .filter(|v| v.contains("openssl-sys"))
                .count(),
            2,
            "{violations:?}"
        );
        // ...while dev/build dependencies never enter the runtime list.
        for excluded in ["tokio", "serde", "anyhow", "clap"] {
            assert!(
                !names.contains(&excluded),
                "{excluded} must not be collected as a runtime dependency"
            );
            assert!(
                !violations.iter().any(|v| v.contains(excluded)),
                "{excluded} must not be flagged from dev/build sections"
            );
        }
        // The `[dependencies.zbus]` subtable body satisfies zbus rules.
        assert!(zbus_violations(&entries).is_empty());

        // A `[dependencies.zbus]` subtable missing a required feature fails.
        let bad_zbus = "[dependencies.zbus]\nversion = \"5\"\ndefault-features = false\nfeatures = [\"async-io\"]\n";
        let bad_entries = parse_toml_section_entries(bad_zbus, "dependencies");
        assert_eq!(bad_entries.len(), 1);
        assert_eq!(bad_entries[0].name, "zbus");
        assert!(zbus_violations(&bad_entries)
            .iter()
            .any(|v| v.contains("blocking-api")));

        // Target-specific dev-dependencies alone produce no runtime entries.
        let dev_only = "[target.'cfg(unix)'.dev-dependencies]\ntokio = \"1\"\n";
        let dev_entries = parse_toml_section_entries(dev_only, "dependencies");
        assert!(dev_entries.is_empty());
        assert!(direct_dependency_violations(&dev_entries).is_empty());

        // Target-specific key entries are collected too.
        let target_keys =
            "[target.'cfg(target_os = \"linux\")'.dependencies]\nrusqlite = \"0.31\"\n";
        let target_entries = parse_toml_section_entries(target_keys, "dependencies");
        assert_eq!(target_entries.len(), 1);
        assert_eq!(target_entries[0].name, "rusqlite");
        assert!(direct_dependency_violations(&target_entries)
            .iter()
            .any(|v| v.contains("rusqlite")));
    }

    #[test]
    fn toolchain_parser_compares_plain_versions_only() {
        let workspace = "[workspace.package]\nrust-version = \"1.85.0\"\n";
        let toolchain = "[toolchain]\nchannel = \"1.85.0\"\n";
        assert!(toolchain_violations(workspace, toolchain).is_empty());
        let mismatched = "[toolchain]\nchannel = \"1.86.0\"\n";
        assert_eq!(toolchain_violations(workspace, mismatched).len(), 1);
        // Workspace-inherited `rust-version.workspace = true` must not be
        // mistaken for the workspace.package value.
        let inherited = "[package]\nrust-version.workspace = true\n\n[workspace.package]\nrust-version = \"1.85.0\"\n";
        assert!(toolchain_violations(inherited, toolchain).is_empty());
    }

    #[test]
    fn filename_helpers_flag_reserved_and_forbidden_names() {
        assert!(is_reserved_device_name("CON"));
        assert!(is_reserved_device_name("con.txt"));
        assert!(is_reserved_device_name("COM1.log"));
        assert!(is_reserved_device_name("lpt9"));
        assert!(!is_reserved_device_name("console.rs"));
        assert!(!is_reserved_device_name("com10.rs"));
        assert!(!is_reserved_device_name("auxiliary.md"));

        assert!(filename_violation_reasons("normal_file.rs").is_empty());
        assert!(filename_violation_reasons("trailing.")
            .iter()
            .any(|r| r.contains("ends with")));
        assert!(filename_violation_reasons("trailing ")
            .iter()
            .any(|r| r.contains("ends with")));
        assert!(filename_violation_reasons("bad:name.rs")
            .iter()
            .any(|r| r.contains("forbidden")));
        assert!(filename_violation_reasons("bad?name.rs")
            .iter()
            .any(|r| r.contains("forbidden")));
        assert!(filename_violation_reasons("NUL")
            .iter()
            .any(|r| r.contains("reserved")));
        assert!(filename_violation_reasons("aux.toml")
            .iter()
            .any(|r| r.contains("reserved")));
    }

    #[test]
    fn path_components_and_case_collisions_cover_directories_and_files() {
        // Component splitting keeps every level, in order.
        assert_eq!(
            relative_path_components(Path::new("Src/Sub/Foo.rs")),
            vec!["Src".to_string(), "Sub".to_string(), "Foo.rs".to_string()]
        );
        assert_eq!(relative_path_components(Path::new("file.rs")).len(), 1);

        // Clean paths produce no collisions and no name violations.
        let clean = vec![
            PathBuf::from("momoji/src/lib.rs"),
            PathBuf::from("momoji/src/main.rs"),
            PathBuf::from("xtask/src/main.rs"),
        ];
        assert!(case_collision_violations(&clean).is_empty());
        assert!(
            relative_path_name_violations(Path::new("/repo"), Path::new("a/b/c.rs")).is_empty()
        );

        // Directory-level collision: `Src/` vs `src/`.
        let dir_collision = vec![PathBuf::from("Src/lib.rs"), PathBuf::from("src/main.rs")];
        let violations = case_collision_violations(&dir_collision);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("Src") && violations[0].contains("src"));

        // File-level collision inside the same (identical-case) directory.
        let file_collision = vec![PathBuf::from("src/Foo.rs"), PathBuf::from("src/foo.rs")];
        let violations = case_collision_violations(&file_collision);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("Foo.rs") && violations[0].contains("foo.rs"));

        // Nested directory collision below a shared parent.
        let nested_collision = vec![PathBuf::from("a/B/c.rs"), PathBuf::from("a/b/d.rs")];
        let violations = case_collision_violations(&nested_collision);
        assert_eq!(violations.len(), 1, "{violations:?}");
        assert!(violations[0].contains("`B`") && violations[0].contains("`b`"));

        // Name rules apply to directory components, not only the leaf.
        let root = Path::new("/repo");
        let reserved_dir = relative_path_name_violations(root, Path::new("src/CON/helper.rs"));
        assert!(
            reserved_dir.iter().any(|v| v.contains("reserved")),
            "{reserved_dir:?}"
        );
        let trailing_dir =
            relative_path_name_violations(root, Path::new("src/trailing. /helper.rs"));
        assert!(
            trailing_dir.iter().any(|v| v.contains("ends with")),
            "{trailing_dir:?}"
        );
        let forbidden_dir = relative_path_name_violations(root, Path::new("src/bad:name.rs"));
        assert!(
            forbidden_dir.iter().any(|v| v.contains("forbidden")),
            "{forbidden_dir:?}"
        );
        let reserved_file = relative_path_name_violations(root, Path::new("src/aux.toml"));
        assert!(
            reserved_file.iter().any(|v| v.contains("reserved")),
            "{reserved_file:?}"
        );
    }

    #[test]
    fn text_hygiene_flags_bom_and_crlf_without_exemptions() {
        let txt = Path::new("notes.txt");
        assert!(text_hygiene_violations(txt, b"hello\n").is_empty());
        assert_eq!(text_hygiene_violations(txt, b"\xef\xbb\xbfhello").len(), 1);
        assert_eq!(text_hygiene_violations(txt, b"hello\r\nworld").len(), 1);
        // No file type is exempt from LF: Windows batch/script files are
        // not part of this Linux-only workspace.
        let bat = Path::new("run.bat");
        assert_eq!(text_hygiene_violations(bat, b"echo hi\r\n").len(), 1);
        let ps1 = Path::new("run.ps1");
        assert_eq!(text_hygiene_violations(ps1, b"echo hi\r\n").len(), 1);
    }

    #[test]
    fn markdown_extractor_skips_fences_comments_and_external_links() {
        let content = "\
# Title\n\
[ok](docs/hardware/kobo.md)\n\
[anchor](docs/hardware/kobo.md#4-display)\n\
[external](https://example.com/x.md)\n\
[mail](mailto:a@example.com)\n\
[pure](#section)\n\
[angle](<docs/some%20file.md> \"Title\")\n\
```text\n\
[fenced](missing/fenced.md)\n\
```\n\
<!-- [commented](docs/images/hero.jpg) -->\n\
[after](../AGENTS.md)\n";
        let links = extract_markdown_relative_links(content);
        assert_eq!(
            links,
            vec![
                ("docs/hardware/kobo.md".to_string(), 2usize),
                ("docs/hardware/kobo.md".to_string(), 3usize),
                ("docs/some file.md".to_string(), 7usize),
                ("../AGENTS.md".to_string(), 12usize),
            ]
        );
        assert_eq!(relative_markdown_target("https://example.com"), None);
        assert_eq!(relative_markdown_target("#only-anchor"), None);
        assert_eq!(
            relative_markdown_target("a/b.md#frag"),
            Some("a/b.md".to_string())
        );
    }

    #[test]
    fn markdown_extractor_ignores_multiline_html_comments() {
        let content = "<!--\n![hero](docs/images/hero.jpg)\n-->\n[real](real.md)\n";
        assert_eq!(
            extract_markdown_relative_links(content),
            vec![("real.md".to_string(), 4usize)]
        );
    }

    #[test]
    fn html_comment_stripping_removes_entire_comment_delimiters() {
        let input = "a<!-- hidden [x](missing.md) -->b [real](r.md)";
        let stripped = strip_html_comments(input);
        // No residue from either delimiter survives.
        assert!(!stripped.contains("<!--"), "{stripped:?}");
        assert!(!stripped.contains("-->"), "{stripped:?}");
        assert!(!stripped.contains("->"), "{stripped:?}");
        assert!(!stripped.contains("missing"), "{stripped:?}");
        assert!(stripped.ends_with("b [real](r.md)"), "{stripped:?}");
        // Character count (and therefore line structure) is preserved.
        assert_eq!(stripped.chars().count(), input.chars().count());
    }

    #[test]
    fn markdown_extractor_skips_inline_code_spans() {
        // Single- and double-backtick examples must not be reported,
        // while real links around them still are. An unclosed backtick
        // is literal text, so the link after it is still extracted.
        let content = "\
`[text](path/to/file.md)` [real](real.md)\n\
`` code `[x](missing.md)` more `` [also](also.md)\n\
`unclosed [x](missing2.md)\n\
[link with `code` in text](linked.md)\n";
        assert_eq!(
            extract_markdown_relative_links(content),
            vec![
                ("real.md".to_string(), 1usize),
                ("also.md".to_string(), 2usize),
                ("missing2.md".to_string(), 3usize),
                ("linked.md".to_string(), 4usize),
            ]
        );
    }

    #[test]
    fn heading_slugs_cover_existing_anchors_and_duplicates() {
        // Real-world anchors (incl. the double-hyphen cases), CJK-safe
        // lowering, duplicate suffixes, and fenced `#` lines ignored.
        let slugs = heading_slugs("## 2. Bluetooth Architecture (MTK Bluedroid over System D-Bus)\n## 3. Input / `evdev` & Virtual Input Nodes\n## 4. Display, Frontlight, Power & Suspend\n## Dup\n## Dup\n```\n# Dup\n```\n");
        assert!(
            slugs.contains("2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus")
                && slugs.contains("3-input--evdev--virtual-input-nodes")
                && slugs.contains("4-display-frontlight-power--suspend")
                && slugs.contains("dup-1")
                && !slugs.contains("dup-2")
        );
    }

    #[test]
    fn word_occurrences_respect_identifier_boundaries() {
        let occ = find_word_occurrences("unsafe { } eprintln! unsafe_fn unsafe", "unsafe");
        assert_eq!(occ.len(), 2);
        assert_eq!(occ[0].line, 1);
        assert_eq!(occ[1].line, 1);
    }

    #[test]
    fn dedicated_test_files_cover_external_unit_test_layouts() {
        let src_root = Path::new("src");
        for relative in [
            "ui/tests.rs",
            "bluetooth/service/tests.rs",
            "app/tests/mod.rs",
            "main/tests.rs",
        ] {
            assert!(
                is_dedicated_test_file(&src_root.join(relative), src_root),
                "{relative} must be recognized as a dedicated unit-test file"
            );
        }
        for relative in ["ui/mod.rs", "bluetooth/service.rs", "main.rs"] {
            assert!(
                !is_dedicated_test_file(&src_root.join(relative), src_root),
                "{relative} contains production code"
            );
        }
    }

    #[test]
    fn var_paths_flagged_only_in_real_string_literals() {
        let bad = "fn f() {\n    let p = \"/var/log/momoji.log\";\n}\n";
        assert_eq!(
            var_path_violations(bad),
            vec![(2usize, "/var/log".to_string())]
        );
        let bad_lib = "let p = concat!(\"/var/lib\", \"/x\");\n";
        assert_eq!(var_path_violations(bad_lib).len(), 1);
        // Comments and test modules are out of scope.
        let innocuous = "// never write to /var/log or /var/lib\nlet p = \"/tmp/momoji.log\";\n";
        assert!(var_path_violations(innocuous).is_empty());
        let in_tests = "#[cfg(test)]\nmod tests {\n    fn t() { let _ = \"/var/log/x\"; }\n}\n";
        assert!(var_path_violations(in_tests).is_empty());
        // Raw string literals are still string literals.
        assert_eq!(var_path_violations("let p = r\"/var/log\";\n").len(), 1);
    }

    #[test]
    fn env_literals_require_registration_and_central_constants() {
        let registered = ["MOMOJI_HOME"];
        let registry_entry = "pub const ENV_HOME: &str = \"MOMOJI_HOME\";\n";
        assert!(env_literal_violations(registry_entry, &registered, true).is_empty());

        let missing = "pub const ENV_NEW: &str = \"MOMOJI_NEW_FLAG\";\n";
        let violations = env_literal_violations(missing, &registered, true);
        assert_eq!(violations.len(), 1);
        assert!(violations[0].1.contains("ENV_VAR_REGISTRY"));

        let raw_consumer = "fn f() { let _ = env::var(\"MOMOJI_HOME\"); }\n";
        let violations = env_literal_violations(raw_consumer, &registered, false);
        assert_eq!(violations.len(), 1);
        assert!(violations[0].1.contains("use a sys_util constant"));

        let ignored = "// MOMOJI_HOME in a comment\n#[cfg(test)]\nmod tests { fn t() { let _ = \"MOMOJI_UNSET_TEST\"; } }\n";
        assert!(env_literal_violations(ignored, &registered, false).is_empty());
        assert!(
            env_literal_violations("let name = \"OTHER_FLAG\";\n", &registered, false).is_empty()
        );
    }

    #[test]
    fn blanket_allow_flags_inner_and_blanket_items() {
        // Any inner allow is blanket scope, even for a pinpoint lint,
        // and whitespace between `# ! [ allow (` is ignored.
        assert_eq!(blanket_allow_violations("#![allow(dead_code)]\n"), vec![1]);
        assert_eq!(
            blanket_allow_violations("# ! [ allow ( warnings ) ]\n"),
            vec![1]
        );
        // An inner blanket allow is reported once, not twice.
        assert_eq!(
            blanket_allow_violations("#![allow(warnings)]\nfn f() {}\n"),
            vec![1]
        );
        assert_eq!(
            blanket_allow_violations("fn f() {}\n#![allow(clippy::all)]\n"),
            vec![2]
        );

        // Outer blanket items, including in multi-item lists.
        assert_eq!(
            blanket_allow_violations("#[allow(warnings)]\nfn f() {}\n"),
            vec![1]
        );
        assert_eq!(
            blanket_allow_violations("#[allow(dead_code, warnings)]\nfn f() {}\n"),
            vec![1]
        );
        assert_eq!(
            blanket_allow_violations("#[allow(warnings, dead_code)]\nfn f() {}\n"),
            vec![1]
        );
        assert_eq!(
            blanket_allow_violations("#[allow(clippy::all)]\nfn f() {}\n"),
            vec![1]
        );
        assert_eq!(
            blanket_allow_violations("#[allow(clippy :: all)]\nfn f() {}\n"),
            vec![1]
        );
        // Multi-line lists are still a single attribute.
        assert_eq!(
            blanket_allow_violations("#[allow(\n    dead_code,\n    warnings\n)]\nfn f() {}\n"),
            vec![1]
        );

        // Nested inside cfg_attr.
        assert_eq!(
            blanket_allow_violations("#[cfg_attr(not(test), allow(clippy::all))]\nfn f() {}\n"),
            vec![1]
        );
        assert_eq!(
            blanket_allow_violations("#[cfg_attr(test, allow(warnings))]\nfn f() {}\n"),
            vec![1]
        );
    }

    #[test]
    fn blanket_allow_permits_pinpoint_allows_and_masked_code() {
        // Pinpoint outer allows are legitimate.
        assert!(
            blanket_allow_violations("#[allow(clippy::too_many_arguments)]\nfn f() {}\n")
                .is_empty()
        );
        assert!(
            blanket_allow_violations("#[allow(clippy::unnecessary_cast)]\nfn f() {}\n").is_empty()
        );
        assert!(blanket_allow_violations("#[allow(dead_code)]\nfn f() {}\n").is_empty());
        assert!(blanket_allow_violations(
            "#[cfg_attr(not(test), allow(clippy::drop_non_drop))]\nfn f() {}\n"
        )
        .is_empty());
        // Token boundaries: longer identifiers are not blanket items.
        assert!(blanket_allow_violations("#[allow(clippy::alloy)]\nfn f() {}\n").is_empty());
        assert!(blanket_allow_violations("#[allow(warnings_count)]\nfn f() {}\n").is_empty());

        // Comments, string literals, and test modules are masked out.
        let innocuous = "// #![allow(warnings)]\nlet s = \"#[allow(clippy::all)]\";\n";
        assert!(blanket_allow_violations(innocuous).is_empty());
        let in_tests = "#[cfg(test)]\nmod tests {\n    #![allow(warnings)]\n    fn t() {}\n}\n";
        assert!(blanket_allow_violations(in_tests).is_empty());
    }

    #[test]
    fn direct_write_scan_flags_unguarded_apis() {
        let bad = "fn f() -> std::io::Result<()> {\n    std::fs::write(\"a\", b\"x\")?;\n    let _ = File::create(\"b\")?;\n    let _ = File::options();\n    let _ = OpenOptions::new().write(true).open(\"c\")?;\n    fs::rename(\"d\", \"e\")?;\n    file.sync_all()?;\n    file.sync_data()?;\n    Ok(())\n}\n";
        let violations = direct_write_violations(bad);
        let needles: Vec<&str> = violations.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(
            needles,
            vec![
                "fs::write(",
                "File::create(",
                "File::options(",
                "OpenOptions::new(",
                "fs::rename(",
                ".sync_all(",
                ".sync_data(",
            ]
        );
        assert_eq!(violations[0].0, 2);
    }

    #[test]
    fn direct_write_scan_permits_atomic_helpers_and_masked_code() {
        // The sys_util helper spellings and read-only opens are not
        // direct-write needles.
        let clean = "fn f() -> std::io::Result<()> {\n    write_atomic_with(p, |f| f.write_all(b\"x\"))?;\n    let _ = File::open(\"x\")?;\n    let _ = std::fs::read(\"x\")?;\n    sync_dir(p)?;\n    sync_file_data(&file)?;\n    Ok(())\n}\n";
        assert!(direct_write_violations(clean).is_empty());
        // Identifier boundaries: `myfs::write(` is a different path head.
        assert!(direct_write_violations("fn f() { myfs::write(\"x\", b\"y\"); }\n").is_empty());
        // Comments, string literals, and test modules are masked out.
        let innocuous =
            "// fs::write(\"x\", b\"y\") and file.sync_all()?;\nlet s = \"File::create(\";\n";
        assert!(direct_write_violations(innocuous).is_empty());
        let in_tests =
            "#[cfg(test)]\nmod tests {\n    fn t() { let _ = std::fs::write(\"x\", b\"y\"); }\n}\n";
        assert!(direct_write_violations(in_tests).is_empty());
    }

    #[test]
    fn item_level_cfg_test_items_are_masked_across_guards() {
        let source = "\
#[cfg(test)]
pub fn helper() {
    let _ = std::fs::write(\"x\", b\"y\");
}
#[cfg(test)]
#[allow(warnings)]
fn warn_ok() {}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn many_args_ok(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {
    let _ = (a, b, c, d, e, f, g, h);
}
#[cfg(test)]
thread_local! {
    static TEST_TLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
";
        assert!(direct_write_violations(source).is_empty());
        assert!(blanket_allow_violations(source).is_empty());
        assert!(too_many_arguments_allow_lines(source).is_empty());
        assert!(mutable_global_state_violations(source).is_empty());
    }

    #[test]
    fn too_many_arguments_scan_handles_allow_expect_multi_and_cfg_attr() {
        let source = "\
#[allow(clippy::too_many_arguments)]
fn a() {}
#[allow(dead_code, clippy :: too_many_arguments)]
fn b() {}
#[expect(clippy::too_many_arguments, reason = \"legacy\")]
fn c() {}
#[cfg_attr(not(test), allow(clippy::too_many_arguments))]
fn d() {}
// #[allow(clippy::too_many_arguments)]
let s = \"#[allow(clippy::too_many_arguments)]\";
#[cfg(test)]
impl Dummy {
    #[allow(clippy::too_many_arguments)]
    fn e(&self) {}
}
";
        assert_eq!(too_many_arguments_allow_lines(source), vec![1, 3, 5, 7]);
    }

    #[test]
    fn mutable_global_state_scan_flags_mutables_and_allows_readonly_oncelock() {
        let bad = "\
thread_local! {
    static BUF: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
static mut COUNT: usize = 0;
static LOCK: std::sync::OnceLock<std::sync::Mutex<u32>> = std::sync::OnceLock::new();
static FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
";
        let violations = mutable_global_state_violations(bad);
        assert_eq!(violations.len(), 4, "{violations:?}");
        assert_eq!(violations[0], (1, "thread_local!".to_string()));
        assert_eq!(violations[1], (4, "static mut".to_string()));
        assert!(violations[2].1.contains("Mutex"), "{violations:?}");
        assert!(violations[3].1.contains("AtomicBool"), "{violations:?}");

        let clean = "\
static PERF_DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static LABELS: &[&'static str] = &[\"a\"];
fn f<'a>(s: &'static mut str) -> &'static str { let _ = s; \"ok\" }
#[cfg(test)]
static mut TEST_ONLY: usize = 0;
";
        assert!(mutable_global_state_violations(clean).is_empty());
    }

    #[test]
    fn ui_forbidden_mut_ref_scan_flags_plain_lifetime_and_qualified_refs() {
        let bad = "\
fn a(v: &mut WriterViewport) {}
fn b<'a>(c: &'a mut crate::writer::PaneLayoutCache) {}
fn c(buf: &mut super::WriterDocumentBuffer) {}
fn d(ime: &mut JapaneseImeController, repo: &mut DraftRepository) {}
";
        let hits = ui_forbidden_mut_ref_violations(bad);
        assert_eq!(
            hits,
            vec![
                (1, "&mut WriterViewport".to_string()),
                (2, "&mut PaneLayoutCache".to_string()),
                (3, "&mut WriterDocumentBuffer".to_string()),
                (4, "&mut JapaneseImeController".to_string()),
                (4, "&mut DraftRepository".to_string()),
            ]
        );

        let clean = "\
fn ok(canvas: &mut GrayCanvas, fonts: &mut SwashFontEngine, vp: &WriterViewport, cache: &PaneLayoutCache) {}
// &mut WriterViewport in comment
#[cfg(test)]
fn t(v: &mut WriterViewport) {}
";
        assert!(ui_forbidden_mut_ref_violations(clean).is_empty());
    }

    #[test]
    fn product_line_ratchet_flags_over_cap_and_stale_entries() {
        let base = std::env::temp_dir().join(format!(
            "momoji_ratchet_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("too_big.rs"), "fn a() {}\nfn b() {}\nfn c() {}\n").unwrap();
        std::fs::write(base.join("shrunk.rs"), "fn a() {}\n").unwrap();
        let violations =
            check_product_line_ratchet(&base, 2, &[("shrunk.rs", 5), ("missing.rs", 10)]);
        let _ = std::fs::remove_dir_all(&base);
        assert!(
            violations
                .iter()
                .any(|v| v.contains("too_big.rs") && v.contains("應拆分為子模組")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|v| v.contains("shrunk.rs") && v.contains("stale entry")),
            "{violations:?}"
        );
        assert!(
            violations
                .iter()
                .any(|v| v.contains("missing.rs") && v.contains("stale entry")),
            "{violations:?}"
        );
    }
}
