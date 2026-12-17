//! Repository hygiene guard (pure `std`, no external crates).
//!
//! Like `arch_deps.rs`, this test locates the workspace root from
//! `CARGO_MANIFEST_DIR` and builds every path with `Path`/`PathBuf`, so it
//! runs identically on Windows 11 and Linux. It enforces:
//!
//! 1. `momoji` direct runtime dependencies stay on the allowlist
//!    (`libc`, `swash`, `unicode-segmentation`, `zbus`) and `zbus` keeps
//!    `default-features = false` with `async-io` + `blocking-api`.
//! 2. Cross-platform / FAT32 file hygiene: no Windows-forbidden file name
//!    characters, trailing dots/spaces, reserved device names, same-dir
//!    case-only collisions, or symlinks; text files carry no UTF-8 BOM
//!    and no CRLF (except `.bat`/`.cmd`/`.ps1`).
//! 3. Root `Cargo.toml` `rust-version` matches `rust-toolchain.toml`
//!    `channel`.
//! 4. Relative Markdown links in every `AGENTS.md` / `README.md` resolve.
//!    (Fenced code blocks, HTML comments, external URLs, and pure
//!    `#anchor` links are skipped; `#anchor` suffixes are stripped.)
//! 5. Every non-test `unsafe` in `momoji/src/` is covered by a safety
//!    comment directly above it: `// SAFETY:` (or `/* SAFETY:`) for
//!    unsafe blocks and `unsafe impl`, and additionally a `/// # Safety`
//!    doc section for `unsafe fn` / `unsafe trait` declarations only.
//!    Intervening attributes, multi-line comments, and
//!    incomplete-expression lines are tolerated, but the search stops
//!    at a blank line, a completed statement, or a line ending in `{`.
//! 6. Non-test `println!` is confined to the `--probe-hw` reporting
//!    files confirmed by inventory.
//! 7. Non-test, non-comment string literals in `momoji/src/` never
//!    reference `/var/log` or `/var/lib`.
//! 8. Non-test `momoji/src/` uses no blanket `allow`: no inner
//!    `#![allow(...)]` attribute (whitespace-insensitive) and no
//!    `allow(warnings)` / `allow(clippy::all)` anywhere in an
//!    attribute list (including `cfg_attr(...)` and multi-item
//!    lists). Pinpoint allows such as
//!    `#[allow(clippy::too_many_arguments)]` remain permitted.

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

const WINDOWS_RESERVED_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Files (relative to `momoji/src/`, `/`-separated) whose non-test code may
/// use `println!` because they implement `--probe-hw` reporting.
/// `main.rs` prints the `[probe]` screen line and delegates to the
/// `print_probe_*` helpers in the other three files.
const PRINTLN_ALLOWED_SRC_FILES: [&str; 5] = [
    "display/fbdev/linux.rs",
    "display/fbdev/stub.rs",
    "hardware.rs",
    "input/discovery.rs",
    "main.rs",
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
        "{check} violations found:\n{}",
        violations.join("\n")
    );
}

// ---------------------------------------------------------------------------
// 2. Workspace file walk + file-name / text hygiene
// ---------------------------------------------------------------------------

fn is_windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end();
    let upper = stem.to_ascii_uppercase();
    WINDOWS_RESERVED_NAMES.contains(&upper.as_str())
}

fn filename_violation_reasons(name: &str) -> Vec<&'static str> {
    let mut reasons = Vec::new();
    if name.chars().any(|c| "<>:\"/\\|?*".contains(c)) {
        reasons.push("contains a Windows-forbidden character (<>:\"/\\|?*)");
    }
    if name.ends_with(' ') || name.ends_with('.') {
        reasons.push("ends with a space or dot");
    }
    if is_windows_reserved_name(name) {
        reasons.push("is a Windows reserved device name");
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
    // such as Windows / default macOS would clash).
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
    let ext = path
        .extension()
        .map(|ext| ext.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let crlf_exempt = matches!(ext.as_str(), "bat" | "cmd" | "ps1");
    if !crlf_exempt && bytes.windows(2).any(|pair| pair == b"\r\n") {
        violations.push(format!(
            "{}: text file contains CRLF line endings (LF required outside .bat/.cmd/.ps1)",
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
// 4. Markdown relative-link check (AGENTS.md / README.md)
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

/// Extract `(target, 1-based line)` for every relative Markdown link
/// `[text](target)`, skipping fenced code blocks, HTML comments, and
/// inline code spans (`` `...` `` / `` ``...`` ``).
fn extract_markdown_relative_links(content: &str) -> Vec<(String, usize)> {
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
            if let Some(target) = relative_markdown_target(&destination) {
                links.push((target, index + 1));
            }
            cursor = dest_end + 1;
        }
    }
    links
}

#[test]
fn markdown_relative_links_in_agents_and_readme_resolve() {
    let root = workspace_root();
    let (files, _) = collect_workspace_files(&root);
    let mut violations = Vec::new();
    let mut scanned = 0usize;
    for file in &files {
        let is_agents = file.file_name().is_some_and(|name| name == "AGENTS.md");
        let is_readme = file.file_name().is_some_and(|name| name == "README.md");
        if !is_agents && !is_readme {
            continue;
        }
        scanned += 1;
        let content = match fs::read_to_string(file) {
            Ok(content) => content,
            Err(err) => {
                violations.push(format!("cannot read {}: {err}", file.display()));
                continue;
            }
        };
        let Some(dir) = file.parent() else { continue };
        for (target, line_no) in extract_markdown_relative_links(&content) {
            let resolved = dir.join(&target);
            if !resolved.exists() {
                violations.push(format!(
                    "{}:{line_no}: broken Markdown link `{target}` (resolved: {})",
                    file.display(),
                    resolved.display()
                ));
            }
        }
    }
    assert!(scanned > 0, "no AGENTS.md / README.md files found");
    assert_no_violations("Markdown relative links", &violations);
}

// ---------------------------------------------------------------------------
// Rust source views: cfg(test) module masking + comment/string stripping
// ---------------------------------------------------------------------------

/// If a string literal starts at `start`, return its exclusive end index.
/// Covers plain, byte, raw, and raw-byte strings.
fn scan_string_literal(chars: &[char], start: usize, prev_is_ident: bool) -> Option<usize> {
    let len = chars.len();
    if !prev_is_ident {
        let prefix_len = if chars[start] == 'b' && start + 1 < len && chars[start + 1] == 'r' {
            Some(2)
        } else if chars[start] == 'r' {
            Some(1)
        } else {
            None
        };
        if let Some(prefix_len) = prefix_len {
            let mut j = start + prefix_len;
            let mut hashes = 0usize;
            while j < len && chars[j] == '#' {
                hashes += 1;
                j += 1;
            }
            if j < len && chars[j] == '"' {
                let mut k = j + 1;
                while k < len {
                    if chars[k] == '"'
                        && (0..hashes).all(|h| k + 1 + h < len && chars[k + 1 + h] == '#')
                    {
                        return Some(k + 1 + hashes);
                    }
                    k += 1;
                }
                return Some(len);
            }
        }
    }
    let quote =
        if !prev_is_ident && chars[start] == 'b' && start + 1 < len && chars[start + 1] == '"' {
            start + 1
        } else if chars[start] == '"' {
            start
        } else {
            return None;
        };
    let mut k = quote + 1;
    while k < len {
        if chars[k] == '\\' {
            k = (k + 2).min(len);
            continue;
        }
        if chars[k] == '"' {
            return Some(k + 1);
        }
        k += 1;
    }
    Some(len)
}

/// Blank comments (always) and string/char literal contents (unless
/// `preserve_strings`). Length and newlines are preserved.
fn strip_comments_and_maybe_strings(input: &str, preserve_strings: bool) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out: Vec<char> = Vec::with_capacity(len);
    let mut i = 0usize;
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';

    while i < len {
        if chars[i] == '/' && i + 1 < len && chars[i + 1] == '/' {
            while i < len && chars[i] != '\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if chars[i] == '/' && i + 1 < len && chars[i + 1] == '*' {
            let mut depth = 0usize;
            while i < len {
                if chars[i] == '/' && i + 1 < len && chars[i + 1] == '*' {
                    depth += 1;
                    out.push(' ');
                    out.push(' ');
                    i += 2;
                    continue;
                }
                if chars[i] == '*' && i + 1 < len && chars[i + 1] == '/' {
                    depth -= 1;
                    out.push(' ');
                    out.push(' ');
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                    continue;
                }
                out.push(if chars[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }

        let prev_is_ident = i > 0 && is_ident(chars[i - 1]);
        if let Some(end) = scan_string_literal(&chars, i, prev_is_ident) {
            for &ch in &chars[i..end] {
                if preserve_strings || ch == '\n' {
                    out.push(ch);
                } else {
                    out.push(' ');
                }
            }
            i = end;
            continue;
        }

        let quote_index =
            if !prev_is_ident && chars[i] == 'b' && i + 1 < len && chars[i + 1] == '\'' {
                Some(i + 1)
            } else if chars[i] == '\'' {
                Some(i)
            } else {
                None
            };
        if let Some(quote) = quote_index {
            let mut end: Option<usize> = None;
            if quote + 1 < len && chars[quote + 1] == '\\' {
                let mut k = quote + 1;
                while k < len && chars[k] != '\n' {
                    if chars[k] == '\\' {
                        k = (k + 2).min(len);
                        continue;
                    }
                    if chars[k] == '\'' {
                        end = Some(k);
                        break;
                    }
                    k += 1;
                }
            } else if quote + 2 < len
                && chars[quote + 1] != '\''
                && chars[quote + 1] != '\n'
                && chars[quote + 2] == '\''
            {
                end = Some(quote + 2);
            }
            if let Some(end) = end {
                for &ch in &chars[i..=end] {
                    if preserve_strings || ch == '\n' {
                        out.push(ch);
                    } else {
                        out.push(' ');
                    }
                }
                i = end + 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.into_iter().collect()
}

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

fn brace_match_end(chars: &[char], brace_index: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = brace_index;
    while i < chars.len() {
        match chars[i] {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Given the position just after a `#[cfg(test)]` attribute (or at a bare
/// `mod`), return `(range_start, brace_index)` for the module body.
/// When `require_tests_name` is set the module must be named `tests`.
fn parse_test_module_brace(
    chars: &[char],
    mut pos: usize,
    require_tests_name: bool,
) -> Option<usize> {
    pos = skip_whitespace(chars, pos);
    let (word, after) = read_word(chars, pos);
    if word == "pub" {
        pos = skip_whitespace(chars, after);
    }
    let (word, after) = read_word(chars, pos);
    if word != "mod" {
        return None;
    }
    pos = skip_whitespace(chars, after);
    let (name, after) = read_word(chars, pos);
    if name.is_empty() || (require_tests_name && name != "tests") {
        return None;
    }
    pos = skip_whitespace(chars, after);
    if pos < chars.len() && chars[pos] == '{' {
        Some(pos)
    } else {
        None
    }
}

fn find_cfg_test_module_ranges(stripped: &str) -> Vec<(usize, usize)> {
    let chars: Vec<char> = stripped.chars().collect();
    let len = chars.len();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;
    while i < len {
        // `#[cfg(test)]` followed by a module body.
        if chars[i] == '#' {
            let mut j = skip_whitespace(&chars, i + 1);
            if j < len && chars[j] == '[' {
                j = skip_whitespace(&chars, j + 1);
                let (word, after) = read_word(&chars, j);
                if word == "cfg" {
                    let mut k = skip_whitespace(&chars, after);
                    if k < len && chars[k] == '(' {
                        k = skip_whitespace(&chars, k + 1);
                        let (inner, after_inner) = read_word(&chars, k);
                        if inner == "test" {
                            k = skip_whitespace(&chars, after_inner);
                            if k < len && chars[k] == ')' {
                                k = skip_whitespace(&chars, k + 1);
                                if k < len && chars[k] == ']' {
                                    if let Some(brace) =
                                        parse_test_module_brace(&chars, k + 1, false)
                                    {
                                        if let Some(end) = brace_match_end(&chars, brace) {
                                            ranges.push((i, end));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // Bare `mod tests { .. }` fallback (parts of a file may omit the
        // attribute, or the module may sit at the tail of the file).
        if chars[i].is_ascii_alphabetic() || chars[i] == '_' {
            let (word, after) = read_word(&chars, i);
            if word == "mod" {
                if let Some(brace) = parse_test_module_brace(&chars, i, true) {
                    if let Some(end) = brace_match_end(&chars, brace) {
                        ranges.push((i, end));
                    }
                }
            }
            i = after.max(i + 1);
            continue;
        }
        i += 1;
    }
    ranges.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut() {
            if range.0 < last.1 {
                last.1 = last.1.max(range.1);
                continue;
            }
        }
        merged.push(range);
    }
    merged
}

fn apply_char_ranges(input: &str, ranges: &[(usize, usize)]) -> String {
    if ranges.is_empty() {
        return input.to_string();
    }
    let mut chars: Vec<char> = input.chars().collect();
    for &(start, end) in ranges {
        let end = end.min(chars.len());
        for slot in chars.iter_mut().take(end).skip(start) {
            if *slot != '\n' {
                *slot = ' ';
            }
        }
    }
    chars.into_iter().collect()
}

/// Returns `(masked_original, stripped, strings_preserved)` views of
/// `input` with every `#[cfg(test)] mod ... {}` / bare `mod tests {}`
/// block blanked out (newlines preserved).
fn mask_test_code(input: &str) -> (String, String, String) {
    let stripped_plain = strip_comments_and_maybe_strings(input, false);
    let ranges = find_cfg_test_module_ranges(&stripped_plain);
    let masked_original = apply_char_ranges(input, &ranges);
    let stripped = apply_char_ranges(&stripped_plain, &ranges);
    let preserved_plain = strip_comments_and_maybe_strings(input, true);
    let preserved = apply_char_ranges(&preserved_plain, &ranges);
    (masked_original, stripped, preserved)
}

#[derive(Debug, Clone, Copy)]
struct WordOccurrence {
    line: usize,
    char_index: usize,
    line_start: usize,
}

fn find_word_occurrences(code: &str, word: &str) -> Vec<WordOccurrence> {
    let chars: Vec<char> = code.chars().collect();
    let mut occurrences = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut line_start = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            line_start = i + 1;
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
                    line_start,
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
// 5. unsafe must carry a safety comment
// ---------------------------------------------------------------------------

fn is_safety_comment_line(trimmed: &str, allow_doc_safety: bool) -> bool {
    let is_comment =
        trimmed.starts_with("//") || trimmed.starts_with("/*") || trimmed.starts_with('*');
    if !is_comment {
        return false;
    }
    // `// SAFETY:` (or `/* SAFETY:`) is required for unsafe blocks and
    // `unsafe impl`. A `/// # Safety` doc section documents the caller
    // contract of an `unsafe fn` / `unsafe trait` declaration only, so
    // it is honored solely when `allow_doc_safety` is set.
    trimmed.contains("SAFETY:") || (allow_doc_safety && trimmed.contains("# Safety"))
}

/// Whether the `unsafe` token starting at `unsafe_start` (a char index in
/// `chars`) begins an `unsafe fn` or `unsafe trait` declaration, as
/// opposed to an `unsafe { ... }` block or an `unsafe impl`.
fn unsafe_keyword_allows_doc_safety(chars: &[char], unsafe_start: usize) -> bool {
    let mut pos = skip_whitespace(chars, unsafe_start + "unsafe".len());
    let (first, after) = read_word(chars, pos);
    if first == "fn" || first == "trait" {
        return true;
    }
    if first == "auto" {
        pos = skip_whitespace(chars, after);
        let (second, _) = read_word(chars, pos);
        return second == "trait";
    }
    false
}

fn has_safety_above(lines: &[&str], line_number: usize, allow_doc_safety: bool) -> bool {
    // `line_number` is 1-based. Walk upwards over the contiguous block of
    // comments / attributes directly above the `unsafe`, allowing
    // incomplete-expression lines such as `let frame =` and multi-line
    // attribute continuations. Stop at a blank line or at the end of a
    // completed statement / block / signature: a line ending in `{`
    // (for example `unsafe fn ioctl_ptr(...) {`) must not let the doc
    // comment above that declaration leak into the function body and
    // wrongly satisfy an inner `unsafe { ... }` block.
    let mut idx = line_number - 1;
    for _ in 0..12 {
        if idx == 0 {
            break;
        }
        idx -= 1;
        let trimmed = lines[idx].trim();
        if trimmed.is_empty() {
            break;
        }
        if is_safety_comment_line(trimmed, allow_doc_safety) {
            return true;
        }
        if trimmed.starts_with("//")
            || trimmed.starts_with("/*")
            || trimmed.starts_with('*')
            || trimmed.starts_with("#[")
        {
            continue;
        }
        if trimmed.ends_with(';') || trimmed.ends_with('}') || trimmed.ends_with('{') {
            break;
        }
        // Incomplete expression or attribute continuation: keep looking.
    }
    false
}

fn unsafe_violations(source: &str) -> Vec<usize> {
    let (masked_original, stripped, _) = mask_test_code(source);
    let lines: Vec<&str> = masked_original.split('\n').collect();
    let original_chars: Vec<char> = masked_original.chars().collect();
    let stripped_chars: Vec<char> = stripped.chars().collect();
    let mut violations = Vec::new();
    for occ in find_word_occurrences(&stripped, "unsafe") {
        let allow_doc_safety = unsafe_keyword_allows_doc_safety(&stripped_chars, occ.char_index);
        let prefix: String = original_chars[occ.line_start..occ.char_index]
            .iter()
            .collect();
        if prefix.contains("SAFETY:") || (allow_doc_safety && prefix.contains("# Safety")) {
            continue;
        }
        if !has_safety_above(&lines, occ.line, allow_doc_safety) {
            violations.push(occ.line);
        }
    }
    violations
}

#[test]
fn non_test_unsafe_in_src_has_safety_comment() {
    let src_root = src_root_path();
    let mut violations = Vec::new();
    for file in collect_src_rs_files(&src_root) {
        let content = read_text_file(&file);
        for line_no in unsafe_violations(&content) {
            violations.push(format!(
                "{}:{line_no}: `unsafe` without a preceding `// SAFETY:` comment \
                 (`/// # Safety` counts only for `unsafe fn` / `unsafe trait`)",
                file.display()
            ));
        }
    }
    assert_no_violations("unsafe SAFETY comments", &violations);
}

// ---------------------------------------------------------------------------
// 6. println! confined to --probe-hw reporting files
// ---------------------------------------------------------------------------

fn println_violations(source: &str, allowed_file: bool) -> Vec<usize> {
    if allowed_file {
        return Vec::new();
    }
    let (_, stripped, _) = mask_test_code(source);
    let chars: Vec<char> = stripped.chars().collect();
    let mut violations = Vec::new();
    for occ in find_word_occurrences(&stripped, "println") {
        let mut j = occ.char_index + "println".len();
        while j < chars.len() && chars[j].is_whitespace() {
            j += 1;
        }
        if j < chars.len() && chars[j] == '!' {
            violations.push(occ.line);
        }
    }
    violations
}

fn src_relative_slash_path(file: &Path, src_root: &Path) -> String {
    let relative = file.strip_prefix(src_root).unwrap_or(file);
    relative
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

#[test]
fn println_in_src_is_limited_to_probe_hw_files() {
    let src_root = src_root_path();
    let mut violations = Vec::new();
    for file in collect_src_rs_files(&src_root) {
        let relative = src_relative_slash_path(&file, &src_root);
        let allowed = PRINTLN_ALLOWED_SRC_FILES.contains(&relative.as_str());
        let content = read_text_file(&file);
        for line_no in println_violations(&content, allowed) {
            violations.push(format!(
                "{}:{line_no}: non-test `println!` outside the `--probe-hw` reporting files {:?}",
                file.display(),
                PRINTLN_ALLOWED_SRC_FILES
            ));
        }
    }
    assert_no_violations("println! scope", &violations);
}

// ---------------------------------------------------------------------------
// 7. No /var/log or /var/lib in non-test string literals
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
// 8. No blanket `allow` in non-test code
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
// Parser unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod parser_tests {
    use std::path::{Path, PathBuf};

    use super::{
        blanket_allow_violations, case_collision_violations, direct_dependency_violations,
        extract_markdown_relative_links, filename_violation_reasons, find_word_occurrences,
        is_windows_reserved_name, parse_toml_section_entries, println_violations,
        relative_markdown_target, relative_path_components, relative_path_name_violations,
        strip_html_comments, text_hygiene_violations, toolchain_violations, unsafe_violations,
        var_path_violations, zbus_violations, HashSet,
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
    fn filename_helpers_flag_windows_hazards() {
        assert!(is_windows_reserved_name("CON"));
        assert!(is_windows_reserved_name("con.txt"));
        assert!(is_windows_reserved_name("COM1.log"));
        assert!(is_windows_reserved_name("lpt9"));
        assert!(!is_windows_reserved_name("console.rs"));
        assert!(!is_windows_reserved_name("com10.rs"));
        assert!(!is_windows_reserved_name("auxiliary.md"));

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
    fn text_hygiene_flags_bom_and_crlf_but_exempts_batch_files() {
        let txt = Path::new("notes.txt");
        assert!(text_hygiene_violations(txt, b"hello\n").is_empty());
        assert_eq!(text_hygiene_violations(txt, b"\xef\xbb\xbfhello").len(), 1);
        assert_eq!(text_hygiene_violations(txt, b"hello\r\nworld").len(), 1);
        let bat = Path::new("run.bat");
        assert!(text_hygiene_violations(bat, b"echo hi\r\n").is_empty());
        let ps1 = Path::new("run.ps1");
        assert!(text_hygiene_violations(ps1, b"echo hi\r\n").is_empty());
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
    fn word_occurrences_respect_identifier_boundaries() {
        let occ = find_word_occurrences("unsafe { } eprintln! unsafe_fn unsafe", "unsafe");
        assert_eq!(occ.len(), 2);
        assert_eq!(occ[0].line, 1);
        assert_eq!(occ[1].line, 1);
    }

    #[test]
    fn unsafe_requires_safety_comment_above() {
        // Compliant: SAFETY immediately above, also with an intervening
        // attribute line and with an incomplete-expression line.
        let ok = "fn f() {\n    // SAFETY: pointer is valid.\n    unsafe { g() }\n}\n";
        assert!(unsafe_violations(ok).is_empty());
        let ok_attr =
            "// SAFETY: the impl is sound.\n#[allow(dead_code)]\nunsafe impl Send for X {}\n";
        assert!(unsafe_violations(ok_attr).is_empty());
        let ok_split = "fn f() {\n    // SAFETY: valid for the frame lifetime.\n    // second line.\n    let frame =\n        unsafe { h() };\n}\n";
        assert!(unsafe_violations(ok_split).is_empty());
        let ok_fn = "/// # Safety\n/// Caller guarantees validity.\n#[cfg(unix)]\nunsafe fn ioctl_ptr() {}\n";
        assert!(unsafe_violations(ok_fn).is_empty());
        let ok_block = "fn f() {\n    /* SAFETY: valid. */\n    unsafe { g() }\n}\n";
        assert!(unsafe_violations(ok_block).is_empty());

        // Missing entirely.
        let bad = "fn f() {\n    unsafe { g() }\n}\n";
        assert_eq!(unsafe_violations(bad), vec![2]);
        // SAFETY separated by a blank line no longer belongs to the block.
        let detached = "fn f() {\n    // SAFETY: stale comment.\n\n    unsafe { g() }\n}\n";
        assert_eq!(unsafe_violations(detached), vec![4]);
        // SAFETY for a previous completed statement must not leak over.
        let leaked = "fn f() {\n    // SAFETY: for g only.\n    g();\n    unsafe { h() }\n}\n";
        assert_eq!(unsafe_violations(leaked), vec![4]);
        // The word inside comments / strings / doc text is not code.
        let innocuous = "/// no `unsafe` machinery needed.\nlet s = \"unsafe\";\n";
        assert!(unsafe_violations(innocuous).is_empty());
        // unsafe inside #[cfg(test)] modules is out of scope.
        let in_tests = "#[cfg(test)]\nmod tests {\n    fn t() { unsafe { g() } }\n}\nfn f() {}\n";
        assert!(unsafe_violations(in_tests).is_empty());
        let tail_tests = "fn f() {}\n#[cfg(test)]\nmod tests {\n    fn t() { unsafe { g() } }\n}\n";
        assert!(unsafe_violations(tail_tests).is_empty());
    }

    #[test]
    fn unsafe_doc_safety_does_not_leak_into_function_body() {
        // Key regression case: `/// # Safety` above an `unsafe fn`
        // satisfies the declaration itself, but must not leak through
        // the `{` ending the signature to excuse an inner unsafe block
        // that has no `// SAFETY:` of its own.
        let leaking = "/// # Safety\n/// Caller guarantees validity.\nunsafe fn ioctl_ptr() {\n    unsafe { g() }\n}\n";
        assert_eq!(unsafe_violations(leaking), vec![4]);
        // The `#[cfg]` attribute between doc comment and declaration
        // (the real `ioctl_ptr` shape) behaves the same way.
        let leaking_cfg = "/// # Safety\n/// Caller guarantees validity.\n#[cfg(all(target_os = \"linux\", not(test)))]\nunsafe fn ioctl_ptr() {\n    unsafe { g() }\n}\n";
        assert_eq!(unsafe_violations(leaking_cfg), vec![5]);

        // An inner block with its own `// SAFETY:` inside an
        // `unsafe fn` is compliant.
        let covered = "/// # Safety\n/// Caller guarantees validity.\nunsafe fn f() {\n    // SAFETY: pointer is valid here.\n    unsafe { g() }\n}\n";
        assert!(unsafe_violations(covered).is_empty());

        // `/// # Safety` also applies to `unsafe trait` declarations.
        let trait_doc =
            "/// # Safety\n/// Implementors must uphold the invariant.\nunsafe trait T {}\n";
        assert!(unsafe_violations(trait_doc).is_empty());

        // ...but a doc section never excuses an unsafe block or impl.
        let block_doc = "fn f() {\n    /// # Safety\n    /// Not a block justification.\n    unsafe { g() }\n}\n";
        assert_eq!(unsafe_violations(block_doc), vec![4]);
        let impl_doc = "/// # Safety\n/// Not an impl justification.\nunsafe impl Send for X {}\n";
        assert_eq!(unsafe_violations(impl_doc), vec![3]);
    }

    #[test]
    fn println_scope_ignores_eprintln_strings_comments_and_tests() {
        let src = "fn f() {\n    println!(\"hi\");\n    eprintln!(\"err\");\n}\n";
        assert_eq!(println_violations(src, false), vec![2]);
        assert!(println_violations(src, true).is_empty());
        let innocuous = "// println!(\"in comment\")\nlet s = \"println!(\\\"in string\\\")\";\n";
        assert!(println_violations(innocuous, false).is_empty());
        let in_tests = "#[cfg(test)]\nmod tests {\n    fn t() { println!(\"test only\"); }\n}\n";
        assert!(println_violations(in_tests, false).is_empty());
        // eprintln! must never be reported as println!.
        assert!(println_violations("fn f() { eprintln!(\"x\"); }\n", false).is_empty());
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
            blanket_allow_violations(
                "#[cfg_attr(not(target_os = \"linux\"), allow(clippy::all))]\nfn f() {}\n"
            ),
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
            "#[cfg_attr(not(target_os = \"linux\"), allow(clippy::drop_non_drop))]\nfn f() {}\n"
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
}
