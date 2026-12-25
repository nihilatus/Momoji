//! Check 2: Workspace file walk + FAT32 / cross-OS file-name & text hygiene.

use crate::common::{assert_no_violations, relative_path_components, workspace_root};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const SKIPPED_DIR_NAMES: [&str; 5] = [".git", "target", "dist", "downloads", "vendor"];

const BINARY_EXTENSIONS: [&str; 24] = [
    "png", "jpg", "jpeg", "gif", "ico", "bmp", "ttf", "otf", "woff", "woff2", "bin", "pdf", "zip",
    "gz", "xz", "bz2", "7z", "exe", "dll", "so", "dylib", "class", "jar", "mp4",
];

const RESERVED_DEVICE_NAMES: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

pub(crate) fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default();
    let stem = stem.trim_end();
    let upper = stem.to_ascii_uppercase();
    RESERVED_DEVICE_NAMES.contains(&upper.as_str())
}

pub(crate) fn filename_violation_reasons(name: &str) -> Vec<&'static str> {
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

/// File-name violations for *every* component of a relative path, so a
/// forbidden or reserved directory name is caught just like a bad file
/// name, not only the leaf component.
pub(crate) fn relative_path_name_violations(root: &Path, relative: &Path) -> Vec<String> {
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
pub(crate) fn case_collision_violations(relative_paths: &[PathBuf]) -> Vec<String> {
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

pub(crate) fn collect_workspace_files(root: &Path) -> (Vec<PathBuf>, Vec<String>) {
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

pub(crate) fn text_hygiene_violations(path: &Path, bytes: &[u8]) -> Vec<String> {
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
