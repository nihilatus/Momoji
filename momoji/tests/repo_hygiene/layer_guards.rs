//! Checks 15 & 16: Mutable global/thread-local state ban in pure/view layers
//! and read-only reference guard for `ui/`.

use crate::common::{
    assert_no_violations, collect_src_rs_files, is_dedicated_test_file, line_number_at,
    read_text_file, read_word, relative_unix_key, skip_whitespace, src_root_path,
};
use momoji_test_support::rust_lex::mask_test_code;
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// 15. Mutable global / thread-local state ban in pure and view layers
// ---------------------------------------------------------------------------

const STATE_FREE_TOP_MODULES: [&str; 10] = [
    "kernel", "sys_util", "assets", "locale", "config", "render", "writer", "ime", "lexicon", "ui",
];

/// Zero exemptions: `PERF_BODY_RENDER` was removed; all `STATE_FREE_TOP_MODULES` remain exempt-free.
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

/// Flags `thread_local!`, `static mut`, and `static` items whose type mentions
/// an interior-mutability primitive. Read-only `OnceLock<T>` (where `T` holds
/// no interior mutability) and `'static` lifetimes are permitted.
pub(crate) fn mutable_global_state_violations(source: &str) -> Vec<(usize, String)> {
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
                 (cap {cap}); keep `STATE_FREE_TOP_MODULES` free of mutable globals \
                 (read-only `OnceLock<T>` is allowed; see docs/developer-map.md)",
                file.display()
            ));
        }
    }

    for required in STATE_FREE_TOP_MODULES {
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

const FORBIDDEN_UI_MUT_TYPES: [&str; 7] = [
    "WriterViewport",
    "PaneLayoutCache",
    "WriterDocumentBuffer",
    "JapaneseImeController",
    "ImeEngine",
    "DraftRepository",
    "InlineDiffCache",
];

/// Scans non-test code under `momoji/src/ui/` for `&mut` (or `&'a mut`)
/// references targeting any type in `FORBIDDEN_UI_MUT_TYPES` (including
/// module-qualified paths such as `crate::writer::PaneLayoutCache` and
/// `dyn`/`impl` trait objects such as `&mut (dyn ImeEngine + Send)`).
pub(crate) fn ui_forbidden_mut_ref_violations(source: &str) -> Vec<(usize, String)> {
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
        // Skip optional grouping `(` and `dyn` / `impl` qualifier.
        while chars.get(p) == Some(&'(') {
            p = skip_whitespace(&chars, p + 1);
        }
        let (qual_word, after_qual) = read_word(&chars, p);
        if qual_word == "dyn" || qual_word == "impl" {
            p = skip_whitespace(&chars, after_qual);
        }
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
                "{}:{line} forbids `{hit}` inside `ui/`; pass immutable `&` snapshots prepared in `writer/viewport` + `app/display/frame_prep.rs` (see docs/developer-map.md)",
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
