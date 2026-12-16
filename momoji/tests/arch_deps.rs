//! Lightweight architecture guard for top-level module dependencies.
//!
//! This integration test uses only the standard library. It scans every
//! `.rs` file under `src/` (including `#[cfg(test)]` code), ignores
//! comments and string literals, and fails when a module uses a forbidden
//! `crate::<module>` edge. Paths are built from `CARGO_MANIFEST_DIR` with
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

fn forbidden_targets(source: &str) -> &'static [&'static str] {
    match source {
        "bluetooth" => &["app", "ui"],
        "input" => &["app", "bluetooth", "ui"],
        "writer" => &["app", "bluetooth", "ui"],
        "ui" => &["app"],
        "display" | "hardware" | "ime" | "render" | "config" | "sys_util" => {
            &["app", "bluetooth", "ui"]
        }
        _ => &[],
    }
}

fn is_forbidden_edge(source: &str, target: &str) -> bool {
    forbidden_targets(source).contains(&target)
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
fn top_level_modules_respect_forbidden_dependency_edges() {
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
                    if is_forbidden_edge(&source, &target) {
                        violations.push(format!(
                            "{}:{} violates rule: {} -> {}",
                            display_path.display(),
                            line_no,
                            source,
                            target
                        ));
                    }
                }
            }
            SourceModule::Unregistered(module) => {
                violations.push(format!(
                    "{}: unregistered top-level module `{module}`; register it in \
                     TOP_LEVEL_MODULES and forbidden_targets in \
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
        find_crate_module_refs, source_module_for, strip_comments_and_strings, SourceModule,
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
}
