//! Checks 5, 6, 7, 12: `/var/log`/`/var/lib`/`/var/run` ban, env registry,
//! blanket-allow ban, and direct runtime file-write allowlist.

use crate::common::{
    assert_no_violations, collect_src_rs_files, find_word_occurrences, is_dedicated_test_file,
    read_text_file, read_word, skip_whitespace, src_root_path, workspace_root,
};
use momoji::sys_util::ENV_VAR_REGISTRY;
use momoji_test_support::rust_lex::mask_test_code;
use std::collections::{HashMap, HashSet};
use std::path::Component;

const VAR_PATH_NEEDLES: [&str; 3] = ["/var/log", "/var/lib", "/var/run"];

// ---------------------------------------------------------------------------
// 5. No /var/log, /var/lib, or /var/run in non-test string literals
// ---------------------------------------------------------------------------

pub(crate) fn var_path_violations(source: &str) -> Vec<(usize, String)> {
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
fn src_strings_do_not_reference_forbidden_var_paths() {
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
    assert_no_violations("/var/log, /var/lib, and /var/run references", &violations);
}

// ---------------------------------------------------------------------------
// 6. Central MOMOJI_* environment-variable registry
// ---------------------------------------------------------------------------

pub(crate) fn env_literal_violations(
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
    let registry_path = root
        .join("momoji")
        .join("src")
        .join("sys_util")
        .join("env.rs");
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
pub(crate) fn blanket_allow_violations(source: &str) -> Vec<usize> {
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
const DIRECT_WRITE_NEEDLES: [&str; 9] = [
    "fs::write(",
    "File::create(",
    "File::create_new(",
    "File::options(",
    "OpenOptions::new(",
    "fs::rename(",
    "fs::copy(",
    ".sync_all(",
    ".sync_data(",
];

/// Designated direct-write sites, keyed by path relative to `momoji/src/`
/// with the exact needles each file may use. Reasons:
/// - `sys_util/atomic.rs`: the atomic-write helpers themselves (`File::create`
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
/// - `runtime/board/kobo_clara_bw.rs`: `trim_tmp_log_if_needed` truncates the transient
///   `/tmp/momoji.log` in place (never persistent user data).
/// - `hardware/power.rs`: sysfs device writes only (frontlight registers,
///   `/sys/power/state`); `bluetooth/mtk/radio.rs`: `/dev/wmtWifi` and
///   `/proc/driver/wmt_dbg`; `display/fbdev/linux.rs`: `/dev/fb0`.
///
/// A new designated site requires a maintainer-approved allowlist entry
/// with its reason (root AGENTS.md §5) — never widen an entry silently.
const DIRECT_WRITE_ALLOWLIST: [(&str, &[&str]); 9] = [
    (
        "sys_util/atomic.rs",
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
    ("runtime/board/kobo_clara_bw.rs", &["fs::write("]),
    ("hardware/power.rs", &["fs::write("]),
    ("bluetooth/mtk/radio.rs", &["fs::write("]),
    ("display/fbdev/linux.rs", &["OpenOptions::new("]),
];

/// `(line, needle)` occurrences of direct-write APIs in the non-test view
/// of `source` (comments, string literals, and `#[cfg(test)]` modules are
/// masked out). Matches must start at an identifier boundary, so
/// `std::fs::write(` counts but `myfs::write(` does not.
pub(crate) fn direct_write_violations(source: &str) -> Vec<(usize, String)> {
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
