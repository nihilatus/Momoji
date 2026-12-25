//! Shared workspace, file-walk, and lexical helpers for `repo_hygiene`.

use std::fs;
use std::path::{Component, Path, PathBuf};

pub(crate) fn workspace_root() -> PathBuf {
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

pub(crate) fn read_text_file(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()))
}

pub(crate) fn assert_no_violations(check: &str, violations: &[String]) {
    assert!(
        violations.is_empty(),
        "{check} violations found:\n{}\n\
         Fix the change, not this guard: editing this test or its allowlist to pass \
         is forbidden; if the rule blocks legitimate work, propose a rule change \
         (root AGENTS.md §5).",
        violations.join("\n")
    );
}

/// Split a relative path into its normal components (lossy strings).
pub(crate) fn relative_path_components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

pub(crate) fn relative_unix_key(file: &Path, root: &Path) -> String {
    let relative = file
        .strip_prefix(root)
        .unwrap_or_else(|_| panic!("{} is outside {}", file.display(), root.display()));
    relative_path_components(relative).join("/")
}

// ---------------------------------------------------------------------------
// Rust source views: cfg(test) module masking + comment/string stripping
// ---------------------------------------------------------------------------

pub(crate) fn skip_whitespace(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

pub(crate) fn read_word(chars: &[char], start: usize) -> (String, usize) {
    let mut i = start;
    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
        i += 1;
    }
    (chars[start..i].iter().collect(), i)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct WordOccurrence {
    pub(crate) line: usize,
    pub(crate) char_index: usize,
}

pub(crate) fn find_word_occurrences(code: &str, word: &str) -> Vec<WordOccurrence> {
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

pub(crate) fn line_number_at(chars: &[char], idx: usize) -> usize {
    chars[..idx.min(chars.len())]
        .iter()
        .filter(|&&c| c == '\n')
        .count()
        + 1
}

pub(crate) fn collect_src_rs_files(src_root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_rs_files(src_root, &mut files);
    files.sort();
    files
}

/// External unit-test modules keep their parent's privacy and module path,
/// but have no inline `#[cfg(test)] mod ... {}` body for `mask_test_code`
/// to remove. Recognize both `tests.rs` and `tests/` layouts explicitly so
/// non-production source rules treat them like the former inline modules.
pub(crate) fn is_dedicated_test_file(file: &Path, src_root: &Path) -> bool {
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

pub(crate) fn src_root_path() -> PathBuf {
    workspace_root().join("momoji").join("src")
}
