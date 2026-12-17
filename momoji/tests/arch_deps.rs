//! Lightweight architecture guard for top-level module dependencies.
//!
//! This integration test uses only the standard library. It scans every
//! `.rs` file under `src/` (including `#[cfg(test)]` code), ignores
//! comments and string literals, and fails when a module uses a forbidden
//! `crate::<module>` or `momoji::<module>` edge (grouped imports such as
//! `crate::{a, b}` / `momoji::{a, b}` included). It also checks
//! `super::<module>` edges, but only for module files directly under
//! `src/` (`src/<mod>.rs` and `src/<mod>/mod.rs`), where `super::` denotes
//! the crate root; in deeper submodules `super::` denotes the parent
//! module, so those references are never flagged. Every module uses the
//! `dep_rule` allowlist: a module may only depend on itself plus the
//! top-level modules listed for it, so a new cross-layer edge fails here
//! instead of slipping in unnoticed. Paths are built from
//! `CARGO_MANIFEST_DIR` with `Path`/`PathBuf`, so the test works on
//! Windows and Linux.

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

/// Returns the allowlist of top-level modules `source` may depend on
/// (self-references `target == source` are always allowed).
///
/// Every entry in `TOP_LEVEL_MODULES` must have an explicit arm here;
/// there is deliberately no permissive wildcard fallback, so a future
/// module added to `TOP_LEVEL_MODULES` without a `dep_rule` arm fails
/// loudly instead of silently becoming unrestricted.
///
/// # Panics
/// Panics if `source` has no explicit arm.
fn dep_rule(source: &str) -> &'static [&'static str] {
    match source {
        "sys_util" | "display" => &[],
        "ime" | "hardware" => &["sys_util"],
        "config" | "input" => &["sys_util", "ime"],
        "render" => &["sys_util", "config"],
        "bluetooth" => &["sys_util", "input"],
        // `writer` deliberately excludes `render`: layout measures text
        // through the writer-owned `TextMeasurer` trait instead.
        "writer" => &["sys_util", "config", "ime"],
        "ui" => &["sys_util", "ime", "config", "render", "writer", "bluetooth"],
        "app" => &[
            "sys_util",
            "ime",
            "config",
            "display",
            "hardware",
            "input",
            "render",
            "writer",
            "bluetooth",
            "ui",
        ],
        other => panic!(
            "no explicit dep_rule branch for module `{other}`; \
             add a dep_rule arm in dep_rule() in momoji/tests/arch_deps.rs"
        ),
    }
}

/// Returns `Some(message)` when the `source -> target` edge is outside
/// `source`'s allowlist, describing the violated rule.
fn violation_message(source: &str, target: &str) -> Option<String> {
    let allowed = dep_rule(source);
    if target != source && !allowed.contains(&target) {
        Some(format!(
            "violates allowlist: {source} -> {target} (allowed: {allowed:?})"
        ))
    } else {
        None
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

/// Find `(prefix, module, line)` for every `<prefix>::<module>` reference
/// in stripped code, for each prefix in `prefixes` (for example `crate`,
/// `momoji`, or `super`). Handles plain paths (`crate::ui::Foo`), inline
/// paths, and grouped imports (`crate::{ui::Foo, writer::Bar}` and
/// `crate::{ui::{...}, ...}`). `pub(crate)` is not a path and is ignored.
fn find_prefixed_module_refs(stripped: &str, prefixes: &[&str]) -> Vec<(String, String, usize)> {
    let chars: Vec<char> = stripped.chars().collect();
    let len = chars.len();
    let mut refs: Vec<(String, String, usize)> = Vec::new();
    let mut i = 0usize;
    let mut line = 1usize;
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';

    while i < len {
        if chars[i] == '\n' {
            line += 1;
            i += 1;
            continue;
        }

        let prev_is_ident = i > 0 && is_ident(chars[i - 1]);
        if prev_is_ident || !(chars[i].is_ascii_alphabetic() || chars[i] == '_') {
            i += 1;
            continue;
        }
        let word_start = i;
        while i < len && is_ident(chars[i]) {
            i += 1;
        }
        let word: String = chars[word_start..i].iter().collect();
        if !prefixes.contains(&word.as_str()) {
            continue;
        }
        let prefix = word;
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
                            refs.push((prefix.clone(), done.0, done.1));
                        }
                        break;
                    }
                    continue;
                }
                if depth == 1 && c == ',' {
                    if let Some(done) = entry.take() {
                        refs.push((prefix.clone(), done.0, done.1));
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
            refs.push((prefix.clone(), name, mod_line));
            continue;
        }
        // `<prefix>::` followed by something else: not a module reference.
    }
    refs
}

/// Find `(module, line)` for every `crate::<module>` reference.
fn find_crate_module_refs(stripped: &str) -> Vec<(String, usize)> {
    find_prefixed_module_refs(stripped, &["crate"])
        .into_iter()
        .map(|(_, module, line)| (module, line))
        .collect()
}

/// Find `(module, line)` for every `momoji::<module>` reference.
///
/// The crate can refer to itself by its external crate name, so these
/// references must obey exactly the same rules as `crate::` references.
fn find_momoji_module_refs(stripped: &str) -> Vec<(String, usize)> {
    find_prefixed_module_refs(stripped, &["momoji"])
        .into_iter()
        .map(|(_, module, line)| (module, line))
        .collect()
}

/// Find `(module, line)` for every `super::<module>` reference.
///
/// Callers must only apply these references to first-layer module files
/// (see [`is_first_layer_module_file`]); deeper files are filtered out by
/// the integration test below.
fn find_super_module_refs(stripped: &str) -> Vec<(String, usize)> {
    find_prefixed_module_refs(stripped, &["super"])
        .into_iter()
        .map(|(_, module, line)| (module, line))
        .collect()
}

/// Returns `true` when `file` is a module file directly under `src/`:
/// either `src/<mod>.rs` or `src/<mod>/mod.rs`. Only in those files does
/// `super::` denote the crate root, so only there can `super::<module>`
/// bypass the `crate::` / `momoji::` dependency rules. In deeper
/// submodules (for example `src/bluetooth/mtk/connect.rs`) `super::`
/// denotes the parent module and must never be flagged.
fn is_first_layer_module_file(file: &Path, src_root: &Path) -> bool {
    let Ok(relative) = file.strip_prefix(src_root) else {
        return false;
    };
    let components: Vec<String> = relative
        .components()
        .filter_map(|component| match component {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    match components.as_slice() {
        [file] => file.ends_with(".rs"),
        [_, file] => file == "mod.rs",
        _ => false,
    }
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
                // `crate::` and the self-referential `momoji::` spellings
                // obey identical rules in every file.
                let mut all_refs = find_crate_module_refs(&stripped);
                all_refs.extend(find_momoji_module_refs(&stripped));
                // `super::` only reaches the crate root from first-layer
                // module files; deeper submodules are exempt because
                // their `super::` denotes the parent module. Restrict to
                // registered top-level modules so an ordinary
                // `super::SomeType` re-export path is not mistaken for a
                // module edge.
                if is_first_layer_module_file(file, &src_root) {
                    all_refs.extend(
                        find_super_module_refs(&stripped)
                            .into_iter()
                            .filter(|(target, _)| TOP_LEVEL_MODULES.contains(&target.as_str())),
                    );
                }
                for (target, line_no) in all_refs {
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
        dep_rule, find_crate_module_refs, find_momoji_module_refs, find_super_module_refs,
        is_first_layer_module_file, is_forbidden_edge, source_module_for,
        strip_comments_and_strings, violation_message, SourceModule, TOP_LEVEL_MODULES,
    };

    fn deps(source: &str) -> Vec<(String, usize)> {
        find_crate_module_refs(&strip_comments_and_strings(source))
    }

    fn momoji_deps(source: &str) -> Vec<(String, usize)> {
        find_momoji_module_refs(&strip_comments_and_strings(source))
    }

    fn super_deps(source: &str) -> Vec<(String, usize)> {
        find_super_module_refs(&strip_comments_and_strings(source))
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
    fn detects_momoji_plain_grouped_and_inline_paths() {
        assert_eq!(
            momoji_deps("use momoji::ui::Foo;"),
            vec![("ui".to_string(), 1usize)]
        );
        assert_eq!(
            momoji_deps("pub use momoji::bluetooth::Bar as Baz;"),
            vec![("bluetooth".to_string(), 1usize)]
        );
        assert_eq!(
            momoji_deps("let value = momoji::writer::Draft::new();"),
            vec![("writer".to_string(), 1usize)]
        );
        assert_eq!(
            momoji_deps("use momoji::{config::AppConfig, ui::{Foo, Bar}};"),
            vec![("config".to_string(), 1usize), ("ui".to_string(), 1usize),]
        );
        assert_eq!(
            momoji_deps("use momoji::{\n    config::AppConfig,\n    ui::Foo,\n};"),
            vec![("config".to_string(), 2usize), ("ui".to_string(), 3usize),]
        );
        // `momoji::` inside comments or strings is not a reference, and
        // merely similar identifiers are not the crate-name prefix.
        assert!(momoji_deps("// momoji::ui::FromComment\nlet t = \"momoji::ui\";").is_empty());
        assert!(momoji_deps("use momoji_extra::ui::Foo;").is_empty());
        assert!(momoji_deps("use crate::ui::Foo;").is_empty());
    }

    #[test]
    fn detects_super_plain_grouped_and_inline_paths() {
        assert_eq!(
            super_deps("use super::ui::Foo;"),
            vec![("ui".to_string(), 1usize)]
        );
        assert_eq!(
            super_deps("let value = super::writer::Draft::new();"),
            vec![("writer".to_string(), 1usize)]
        );
        assert_eq!(
            super_deps("use super::{config::AppConfig, ui::{Foo, Bar}};"),
            vec![("config".to_string(), 1usize), ("ui".to_string(), 1usize),]
        );
        assert_eq!(
            super_deps("use super::{\n    config::AppConfig,\n    ui::Foo,\n};"),
            vec![("config".to_string(), 2usize), ("ui".to_string(), 3usize),]
        );
        // A glob re-export names no module, and comments/strings are ignored.
        assert!(super_deps("use super::*;").is_empty());
        assert!(super_deps("// super::ui::FromComment\nlet t = \"super::ui\";").is_empty());
        assert!(super_deps("use crate::ui::Foo;").is_empty());
        // The generic finder also reports non-module items; the
        // integration test filters those to registered top-level modules.
        assert_eq!(
            super_deps("use super::{DisplayError, Waveform};"),
            vec![
                ("DisplayError".to_string(), 1usize),
                ("Waveform".to_string(), 1usize),
            ]
        );
    }

    #[test]
    fn super_rules_apply_only_to_first_layer_module_files() {
        let src_root = PathBuf::from("src");
        let is_first = |parts: &[&str]| {
            let mut path = src_root.clone();
            for part in parts {
                path.push(part);
            }
            is_first_layer_module_file(&path, &src_root)
        };

        // `src/<mod>.rs` and `src/<mod>/mod.rs`: `super::` is the crate root.
        assert!(is_first(&["config.rs"]));
        assert!(is_first(&["sys_util.rs"]));
        assert!(is_first(&["display", "mod.rs"]));
        assert!(is_first(&["ui", "mod.rs"]));

        // Deeper submodules: `super::` is the parent module, never the
        // crate root, so these must not be flagged even when the finder
        // sees a `super::<top-level>` spelling.
        assert!(!is_first(&["bluetooth", "mtk", "connect.rs"]));
        assert!(!is_first(&["bluetooth", "agent.rs"]));
        assert!(!is_first(&["ui", "overlay_menu", "tab_basic.rs"]));
        assert!(!is_first(&["ui", "overlay_menu", "mod.rs"]));
        assert!(!is_first(&["input", "evdev.rs"]));

        // A path outside `src/` is never a first-layer module file.
        let outside = PathBuf::from("tests").join("arch_deps.rs");
        assert!(!is_first_layer_module_file(&outside, &src_root));
    }

    #[test]
    fn deep_submodule_super_refs_do_not_become_top_level_edges() {
        // `src/bluetooth/mtk/connect.rs` belongs to the `bluetooth`
        // top-level module, but its `super::` is `bluetooth::mtk`, not
        // the crate root. The integration test therefore ignores the
        // `super::ui` spelling below instead of reporting a forbidden
        // `bluetooth -> ui` edge.
        let src_root = PathBuf::from("src");
        let deep = src_root.join("bluetooth").join("mtk").join("connect.rs");
        assert_eq!(
            source_module_for(&deep, &src_root),
            SourceModule::Registered("bluetooth".to_string())
        );
        assert!(!is_first_layer_module_file(&deep, &src_root));
        assert_eq!(
            super_deps("use super::ui::Foo;"),
            vec![("ui".to_string(), 1usize)]
        );
        assert!(is_forbidden_edge("bluetooth", "ui"));

        // The same spelling in a first-layer file (`src/display/mod.rs`)
        // does denote the crate root and is subject to the rules.
        let first = src_root.join("display").join("mod.rs");
        assert!(is_first_layer_module_file(&first, &src_root));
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
        assert_eq!(dep_rule("sys_util"), &[] as &[&str]);
        assert_eq!(dep_rule("ime"), &["sys_util"]);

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
            Some(
                "violates allowlist: writer -> app (allowed: [\"sys_util\", \"config\", \"ime\"])"
            )
        );
        assert_eq!(
            violation_message("writer", "render").as_deref(),
            Some("violates allowlist: writer -> render (allowed: [\"sys_util\", \"config\", \"ime\"])")
        );
    }

    #[test]
    fn allowlist_rules_cover_every_module() {
        assert_eq!(dep_rule("sys_util"), &[] as &[&str]);
        assert_eq!(dep_rule("display"), &[] as &[&str]);
        assert_eq!(dep_rule("ime"), &["sys_util"]);
        assert_eq!(dep_rule("hardware"), &["sys_util"]);
        assert_eq!(dep_rule("config"), &["sys_util", "ime"]);
        assert_eq!(dep_rule("input"), &["sys_util", "ime"]);
        assert_eq!(dep_rule("render"), &["sys_util", "config"]);
        assert_eq!(dep_rule("bluetooth"), &["sys_util", "input"]);
        assert_eq!(dep_rule("writer"), &["sys_util", "config", "ime"]);
        assert_eq!(
            dep_rule("ui"),
            &["sys_util", "ime", "config", "render", "writer", "bluetooth"]
        );
        assert_eq!(
            dep_rule("app"),
            &[
                "sys_util",
                "ime",
                "config",
                "display",
                "hardware",
                "input",
                "render",
                "writer",
                "bluetooth",
                "ui",
            ]
        );

        assert!(is_forbidden_edge("bluetooth", "app"));
        assert!(is_forbidden_edge("bluetooth", "ui"));
        assert!(!is_forbidden_edge("bluetooth", "input"));
        assert!(!is_forbidden_edge("bluetooth", "sys_util"));

        assert!(is_forbidden_edge("input", "app"));
        assert!(is_forbidden_edge("input", "bluetooth"));
        assert!(is_forbidden_edge("input", "ui"));
        assert!(!is_forbidden_edge("input", "ime"));

        assert!(is_forbidden_edge("writer", "app"));
        assert!(is_forbidden_edge("writer", "bluetooth"));
        assert!(is_forbidden_edge("writer", "ui"));
        // `writer -> render` is locked out by the allowlist.
        assert!(is_forbidden_edge("writer", "render"));
        assert!(!is_forbidden_edge("writer", "config"));
        assert!(!is_forbidden_edge("writer", "ime"));

        assert!(is_forbidden_edge("ui", "app"));
        assert!(is_forbidden_edge("ui", "display"));
        assert!(is_forbidden_edge("ui", "hardware"));
        assert!(is_forbidden_edge("ui", "input"));
        assert!(!is_forbidden_edge("ui", "writer"));

        for source in ["display", "hardware", "render", "config"] {
            assert!(is_forbidden_edge(source, "app"), "{source} -> app");
            assert!(
                is_forbidden_edge(source, "bluetooth"),
                "{source} -> bluetooth"
            );
            assert!(is_forbidden_edge(source, "ui"), "{source} -> ui");
            assert!(is_forbidden_edge(source, "writer"), "{source} -> writer");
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
        // (instead of silently becoming unrestricted).
        for module in TOP_LEVEL_MODULES {
            let _ = dep_rule(module);
        }
        assert_eq!(dep_rule("display"), &[] as &[&str]);
    }

    #[test]
    #[should_panic(expected = "no explicit dep_rule branch")]
    fn dep_rule_panics_for_modules_without_explicit_branch() {
        let _ = dep_rule("not_a_registered_module");
    }
}
