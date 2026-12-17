//! Lightweight architecture guard for top-level module dependencies.
//!
//! This integration test uses only the standard library. It scans every
//! `.rs` file under `src/` (including `#[cfg(test)]` code), ignores
//! comments and string literals, and fails when a module uses a forbidden
//! `crate::<module>` edge. Most modules use a `DepRule::Forbid` blacklist,
//! while the pure core modules `sys_util` (no cross-module edges) and
//! `ime` (only `sys_util`, plus self-references) use a `DepRule::Allow`
//! allowlist. Paths are built from `CARGO_MANIFEST_DIR` with
//! `Path`/`PathBuf`, so the test works on Windows and Linux.

use std::fs;
use std::path::{Component, Path, PathBuf};

const TOP_LEVEL_MODULES: [&str; 11] = [
    "app",
    "bluetooth",
    "config",
    "display",
    "hardware",
    "ime",
    "input",
    "render",
    "sys_util",
    "ui",
    "writer",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DepRule {
    /// Explicitly forbids edges to listed modules.
    Forbid(&'static [&'static str]),
    /// Allows edges ONLY to listed modules (plus self-references `target == source`).
    Allow(&'static [&'static str]),
}

/// Returns the dependency rule for `source`.
///
/// Every entry in `TOP_LEVEL_MODULES` must have an explicit arm here;
/// there is deliberately no permissive wildcard fallback, so a future
/// module added to `TOP_LEVEL_MODULES` without a `dep_rule` arm fails
/// loudly instead of silently becoming unrestricted.
///
/// # Panics
/// Panics if `source` has no explicit arm.
fn dep_rule(source: &str) -> DepRule {
    match source {
        "app" => DepRule::Forbid(&[]),
        "sys_util" => DepRule::Allow(&[]),
        "ime" => DepRule::Allow(&["sys_util"]),
        "bluetooth" => DepRule::Forbid(&["app", "ui"]),
        "input" | "writer" => DepRule::Forbid(&["app", "bluetooth", "ui"]),
        "ui" => DepRule::Forbid(&["app"]),
        "display" | "hardware" | "render" | "config" => {
            DepRule::Forbid(&["app", "bluetooth", "ui"])
        }
        other => panic!(
            "no explicit dep_rule branch for module `{other}`; \
             add a DepRule arm in dep_rule() in momoji/tests/arch_deps.rs"
        ),
    }
}

/// Returns `Some(message)` when the `source -> target` edge violates
/// `dep_rule(source)`, describing the violated forbid/allow rule.
fn violation_message(source: &str, target: &str) -> Option<String> {
    match dep_rule(source) {
        DepRule::Forbid(forbidden) if forbidden.contains(&target) => {
            Some(format!("violates rule: {source} -> {target}"))
        }
        DepRule::Allow(allowed) if target != source && !allowed.contains(&target) => Some(format!(
            "violates allowlist: {source} -> {target} (allowed: {allowed:?})"
        )),
        _ => None,
    }
}

fn is_forbidden_edge(source: &str, target: &str) -> bool {
    violation_message(source, target).is_some()
}

#[derive(Debug, PartialEq, Eq)]
enum SourceModule {
    /// `src/lib.rs` / `src/main.rs`: exempt from dependency checks.
    RootEntry,
    /// A top-level module registered in `TOP_LEVEL_MODULES`.
    Registered(String),
    /// Any other top-level `.rs` file or directory: must be registered.
    Unregistered(String),
}

fn source_module_for(file: &Path, src_root: &Path) -> SourceModule {
    let Ok(relative) = file.strip_prefix(src_root) else {
        return SourceModule::Unregistered(
            file.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| file.to_string_lossy().into_owned()),
        );
    };
    let components: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if components.is_empty() {
        return SourceModule::Unregistered(String::new());
    }
    if components.len() == 1 && (components[0] == "lib.rs" || components[0] == "main.rs") {
        return SourceModule::RootEntry;
    }
    let candidate = if components.len() >= 2 {
        components[0].clone()
    } else {
        Path::new(&components[0])
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| components[0].clone())
    };
    if TOP_LEVEL_MODULES.contains(&candidate.as_str()) {
        SourceModule::Registered(candidate)
    } else {
        SourceModule::Unregistered(candidate)
    }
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

/// Replace comments and string/char literal contents with spaces.
///
/// Newlines are preserved so reported line numbers match the original file.
/// Rust block comments nest; raw strings (`r"..."`, `r#"..."#`, `br"..."`)
/// are recognized, and char literals are distinguished from lifetimes
/// (for example `'"'` is a char, while `'a` in `&'a str` is a lifetime).
fn strip_comments_and_strings(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out: Vec<char> = Vec::with_capacity(len);
    let mut i = 0usize;
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';

    while i < len {
        // Line comment.
        if chars[i] == '/' && i + 1 < len && chars[i + 1] == '/' {
            while i < len && chars[i] != '\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }

        // Block comment (Rust block comments nest).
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

        // Strings: "...", b"...", r"..."/r#"..."#, and br variants.
        if let Some(end) = scan_string_literal(&chars, i, prev_is_ident) {
            for &ch in &chars[i..end] {
                out.push(if ch == '\n' { '\n' } else { ' ' });
            }
            i = end;
            continue;
        }

        // Char / byte-char literals, distinguished from lifetimes.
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
                    out.push(if ch == '\n' { '\n' } else { ' ' });
                }
                i = end + 1;
                continue;
            }
            // Otherwise this is a lifetime such as `'a`; fall through.
        }

        out.push(chars[i]);
        i += 1;
    }
    out.into_iter().collect()
}

/// If a string literal starts at `start`, return the exclusive end index
/// (just past the closing delimiter, or `chars.len()` if unterminated).
/// Covers plain, byte, raw, and raw byte strings.
fn scan_string_literal(chars: &[char], start: usize, prev_is_ident: bool) -> Option<usize> {
    let len = chars.len();

    // Raw strings: r"...", r#"..."#, br"...", br#"..."#.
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

    // Plain ("...") and byte (b"...") strings.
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

/// Find `(module, line)` for every `crate::<module>` reference in stripped
/// code. Handles plain paths (`crate::ui::Foo`), inline paths, and grouped
/// imports (`crate::{ui::Foo, writer::Bar}` and `crate::{ui::{...}, ...}`).
/// `pub(crate)` is not a path and is ignored.
fn find_crate_module_refs(stripped: &str) -> Vec<(String, usize)> {
    let chars: Vec<char> = stripped.chars().collect();
    let len = chars.len();
    let mut refs: Vec<(String, usize)> = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';

    while i < len {
        if chars[i] == '\n' {
            line += 1;
            i += 1;
            continue;
        }

        let starts_crate = i + 5 <= len
            && chars[i] == 'c'
            && chars[i + 1] == 'r'
            && chars[i + 2] == 'a'
            && chars[i + 3] == 't'
            && chars[i + 4] == 'e';
        let prev_is_ident = i > 0 && is_ident(chars[i - 1]);
        let next_is_ident = i + 5 < len && is_ident(chars[i + 5]);
        if !starts_crate || prev_is_ident || next_is_ident {
            i += 1;
            continue;
        }

        i += 5;
        while i < len && chars[i].is_whitespace() {
            if chars[i] == '\n' {
                line += 1;
            }
            i += 1;
        }
        if !(i + 1 < len && chars[i] == ':' && chars[i + 1] == ':') {
            continue;
        }
        i += 2;
        while i < len && chars[i].is_whitespace() {
            if chars[i] == '\n' {
                line += 1;
            }
            i += 1;
        }
        if i >= len {
            break;
        }

        if chars[i] == '{' {
            // Grouped import: crate::{a, b::..., c::{...}}.
            i += 1;
            let mut depth = 1usize;
            let mut entry: Option<(String, usize)> = None;
            while i < len && depth > 0 {
                let c = chars[i];
                if c == '\n' {
                    line += 1;
                    i += 1;
                    continue;
                }
                if c == '{' {
                    depth += 1;
                    i += 1;
                    continue;
                }
                if c == '}' {
                    depth -= 1;
                    i += 1;
                    if depth == 0 {
                        if let Some(done) = entry.take() {
                            refs.push(done);
                        }
                        break;
                    }
                    continue;
                }
                if depth == 1 && c == ',' {
                    if let Some(done) = entry.take() {
                        refs.push(done);
                    }
                    i += 1;
                    continue;
                }
                if depth == 1 && entry.is_none() && (c.is_ascii_alphabetic() || c == '_') {
                    let entry_line = line;
                    if c == 'r'
                        && i + 2 < len
                        && chars[i + 1] == '#'
                        && (chars[i + 2].is_ascii_alphabetic() || chars[i + 2] == '_')
                    {
                        i += 2;
                    }
                    let mut name = String::new();
                    while i < len && is_ident(chars[i]) {
                        name.push(chars[i]);
                        i += 1;
                    }
                    entry = Some((name, entry_line));
                    continue;
                }
                i += 1;
            }
            continue;
        }

        if chars[i].is_ascii_alphabetic() || chars[i] == '_' {
            let mod_line = line;
            if chars[i] == 'r'
                && i + 2 < len
                && chars[i + 1] == '#'
                && (chars[i + 2].is_ascii_alphabetic() || chars[i + 2] == '_')
            {
                i += 2;
            }
            let mut name = String::new();
            while i < len && is_ident(chars[i]) {
                name.push(chars[i]);
                i += 1;
            }
            refs.push((name, mod_line));
            continue;
        }
        // `crate::` followed by something else: not a module reference.
    }
    refs
}

#[test]
fn top_level_modules_respect_dependency_rules() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let src_root = manifest_dir.join("src");
    assert!(
        src_root.is_dir(),
        "src directory not found: {}",
        src_root.display()
    );

    let mut files: Vec<PathBuf> = Vec::new();
    collect_rs_files(&src_root, &mut files);
    assert!(
        !files.is_empty(),
        "no .rs files found under {}",
        src_root.display()
    );

    let mut violations: Vec<String> = Vec::new();
    for file in &files {
        let display_path = file.strip_prefix(&manifest_dir).unwrap_or(file);
        match source_module_for(file, &src_root) {
            SourceModule::RootEntry => continue,
            SourceModule::Registered(source) => {
                let content = fs::read_to_string(file)
                    .unwrap_or_else(|err| panic!("failed to read {}: {err}", file.display()));
                let stripped = strip_comments_and_strings(&content);
                for (target, line_no) in find_crate_module_refs(&stripped) {
                    if let Some(message) = violation_message(&source, &target) {
                        violations.push(format!(
                            "{}:{} {}",
                            display_path.display(),
                            line_no,
                            message
                        ));
                    }
                }
            }
            SourceModule::Unregistered(module) => {
                violations.push(format!(
                    "{}: unregistered top-level module `{module}`; register it in \
                     TOP_LEVEL_MODULES and dep_rule in \
                     momoji/tests/arch_deps.rs",
                    display_path.display()
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "forbidden module dependencies or unregistered modules found:\n{}",
        violations.join("\n")
    );
}

#[cfg(test)]
mod parser_tests {
    use std::path::PathBuf;

    use super::{
        dep_rule, find_crate_module_refs, is_forbidden_edge, source_module_for,
        strip_comments_and_strings, violation_message, DepRule, SourceModule, TOP_LEVEL_MODULES,
    };

    fn deps(source: &str) -> Vec<(String, usize)> {
        find_crate_module_refs(&strip_comments_and_strings(source))
    }

    #[test]
    fn detects_plain_use_and_inline_crate_paths() {
        assert_eq!(
            deps("use crate::ui::Foo;"),
            vec![("ui".to_string(), 1usize)]
        );
        assert_eq!(deps("use crate::ui;"), vec![("ui".to_string(), 1usize)]);
        assert_eq!(
            deps("pub use crate::bluetooth::Bar as Baz;"),
            vec![("bluetooth".to_string(), 1usize)]
        );
        assert_eq!(
            deps("let value = crate::ui::Foo::new();"),
            vec![("ui".to_string(), 1usize)]
        );
        // Lifetimes must not be mistaken for char literals.
        assert_eq!(
            deps("fn f<'a>(_: &'a str) -> crate::writer::Baz { todo!() }"),
            vec![("writer".to_string(), 1usize)]
        );
    }

    #[test]
    fn detects_grouped_use_statements() {
        assert_eq!(
            deps("use crate::{config::AppConfig, ui::{Foo, Bar}};"),
            vec![("config".to_string(), 1usize), ("ui".to_string(), 1usize),]
        );
        assert_eq!(
            deps("use crate::{a, ui::Foo};"),
            vec![("a".to_string(), 1usize), ("ui".to_string(), 1usize)]
        );
        assert_eq!(
            deps("use crate::{\n    config::AppConfig,\n    ui::Foo,\n};"),
            vec![("config".to_string(), 2usize), ("ui".to_string(), 3usize),]
        );
    }

    #[test]
    fn ignores_comments_and_strings_and_preserves_line_numbers() {
        let source = "// use crate::ui::FromLineComment;\n/* crate::app::FromBlockComment\n   /* crate::bluetooth::Nested */ crate::ui::StillComment */\nlet text = \"crate::ui::FromString\";\nlet raw = r#\"crate::ui::FromRawString\"#;\nlet quote = '\"';\ncrate::writer::Real;";
        assert_eq!(deps(source), vec![("writer".to_string(), 7usize)]);
        assert!(deps("pub(crate) fn f() {}").is_empty());
    }

    #[test]
    fn classifies_root_registered_and_unregistered_modules() {
        let src_root = PathBuf::from("src");
        let classify = |parts: &[&str]| {
            let mut path = src_root.clone();
            for part in parts {
                path.push(part);
            }
            source_module_for(&path, &src_root)
        };

        assert_eq!(classify(&["lib.rs"]), SourceModule::RootEntry);
        assert_eq!(classify(&["main.rs"]), SourceModule::RootEntry);
        assert_eq!(
            classify(&["bluetooth", "mtk", "parser.rs"]),
            SourceModule::Registered("bluetooth".to_string())
        );
        assert_eq!(
            classify(&["config.rs"]),
            SourceModule::Registered("config".to_string())
        );
        assert_eq!(
            classify(&["export", "mod.rs"]),
            SourceModule::Unregistered("export".to_string())
        );
        assert_eq!(
            classify(&["foo.rs"]),
            SourceModule::Unregistered("foo".to_string())
        );
    }

    #[test]
    fn allowlist_rules_lock_core_modules_to_declared_edges() {
        assert_eq!(dep_rule("sys_util"), DepRule::Allow(&[]));
        assert_eq!(dep_rule("ime"), DepRule::Allow(&["sys_util"]));

        // `ime` may only depend on itself and `sys_util`.
        assert!(!is_forbidden_edge("ime", "ime"));
        assert!(!is_forbidden_edge("ime", "sys_util"));
        for target in ["writer", "render", "config", "app", "ui", "bluetooth"] {
            assert!(
                is_forbidden_edge("ime", target),
                "ime -> {target} must be forbidden"
            );
        }

        // `sys_util` may only depend on itself (no cross-module edges).
        assert!(!is_forbidden_edge("sys_util", "sys_util"));
        for target in [
            "ime",
            "config",
            "render",
            "writer",
            "app",
            "ui",
            "bluetooth",
        ] {
            assert!(
                is_forbidden_edge("sys_util", target),
                "sys_util -> {target} must be forbidden"
            );
        }
    }

    #[test]
    fn allowlist_violation_message_lists_allowed_modules() {
        assert_eq!(
            violation_message("ime", "writer").as_deref(),
            Some("violates allowlist: ime -> writer (allowed: [\"sys_util\"])")
        );
        assert_eq!(
            violation_message("sys_util", "ime").as_deref(),
            Some("violates allowlist: sys_util -> ime (allowed: [])")
        );
        assert_eq!(violation_message("ime", "ime"), None);
        assert_eq!(violation_message("ime", "sys_util"), None);
        assert_eq!(violation_message("sys_util", "sys_util"), None);
        assert_eq!(
            violation_message("writer", "app").as_deref(),
            Some("violates rule: writer -> app")
        );
    }

    #[test]
    fn forbid_rules_keep_existing_edges_unchanged() {
        assert_eq!(dep_rule("bluetooth"), DepRule::Forbid(&["app", "ui"]));
        assert!(is_forbidden_edge("bluetooth", "app"));
        assert!(is_forbidden_edge("bluetooth", "ui"));
        assert!(!is_forbidden_edge("bluetooth", "writer"));

        assert!(is_forbidden_edge("input", "app"));
        assert!(is_forbidden_edge("input", "bluetooth"));
        assert!(is_forbidden_edge("input", "ui"));
        assert!(!is_forbidden_edge("input", "ime"));

        assert!(is_forbidden_edge("writer", "app"));
        assert!(is_forbidden_edge("writer", "bluetooth"));
        assert!(is_forbidden_edge("writer", "ui"));
        // `writer -> render` remains temporarily allowed.
        assert!(!is_forbidden_edge("writer", "render"));

        assert!(is_forbidden_edge("ui", "app"));
        assert!(!is_forbidden_edge("ui", "writer"));

        for source in ["display", "hardware", "render", "config"] {
            assert!(is_forbidden_edge(source, "app"), "{source} -> app");
            assert!(
                is_forbidden_edge(source, "bluetooth"),
                "{source} -> bluetooth"
            );
            assert!(is_forbidden_edge(source, "ui"), "{source} -> ui");
        }
        assert!(!is_forbidden_edge("render", "config"));
        assert!(!is_forbidden_edge("config", "ime"));
        assert!(!is_forbidden_edge("app", "ui"));
    }

    #[test]
    fn every_top_level_module_has_explicit_dep_rule() {
        // `dep_rule` panics when a module has no explicit arm, so merely
        // calling it for every registered module fails loudly if a future
        // module is added to `TOP_LEVEL_MODULES` without a `dep_rule` arm
        // (instead of silently becoming unrestricted `Forbid(&[])`).
        for module in TOP_LEVEL_MODULES {
            let _ = dep_rule(module);
        }
        assert_eq!(dep_rule("app"), DepRule::Forbid(&[]));
    }

    #[test]
    #[should_panic(expected = "no explicit dep_rule branch")]
    fn dep_rule_panics_for_modules_without_explicit_branch() {
        let _ = dep_rule("not_a_registered_module");
    }
}
