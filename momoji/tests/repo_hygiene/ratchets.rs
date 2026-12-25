//! Checks 13 & 14: Non-test product-line ratchet and `clippy::too_many_arguments` ratchet.

use crate::common::{
    assert_no_violations, collect_src_rs_files, find_word_occurrences, is_dedicated_test_file,
    read_text_file, relative_unix_key, skip_whitespace, src_root_path, workspace_root,
};
use momoji_test_support::rust_lex::{count_product_lines, mask_test_code};
use std::collections::HashMap;
use std::path::Path;

// ---------------------------------------------------------------------------
// 13. Non-test product-line ratchet
// ---------------------------------------------------------------------------

const MOMOJI_MAX_PRODUCT_LINES: usize = 750;
const XTASK_MAX_PRODUCT_LINES: usize = 700;

/// Legacy oversized production files under `momoji/src/` (empty since
/// Phase 5B; finalized at the 750-product-line ceiling in Phase 6 with
/// zero exceptions).
const LEGACY_MAX_LINES_MOMOJI: [(&str, usize); 0] = [];

/// Legacy oversized production files under `xtask/src/` (path relative to
/// `xtask/src/` -> maximum allowed non-test product lines).
const LEGACY_MAX_LINES_XTASK: [(&str, usize); 3] = [
    ("ime_eval.rs", 1642),
    ("sim/harness.rs", 1114),
    ("sim/replay.rs", 1190),
];

pub(crate) fn check_product_line_ratchet(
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
/// Down from 14 -> 13 (Phase 3A) -> 11 (Phase 3B) -> 1 (Phase 5A) -> 0
/// (Phase 5B: eliminated `app/mod.rs` via `WriterAppDeps`).
const MAX_TOO_MANY_ARGUMENTS_MOMOJI: usize = 0;

const TOO_MANY_ARGUMENTS_ALLOWLIST: [(&str, usize); 0] = [];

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
pub(crate) fn too_many_arguments_allow_lines(source: &str) -> Vec<usize> {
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
