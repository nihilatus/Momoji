//! Checks 1 & 3: Direct-dependency allowlist, `zbus` features, and toolchain alignment.

use crate::common::{assert_no_violations, read_text_file, workspace_root};

const ALLOWED_DIRECT_DEPENDENCIES: [&str; 4] = ["libc", "swash", "unicode-segmentation", "zbus"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TomlEntry {
    pub(crate) name: String,
    pub(crate) value: String,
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
pub(crate) fn parse_toml_section_entries(toml: &str, wanted_section: &str) -> Vec<TomlEntry> {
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

pub(crate) fn direct_dependency_violations(entries: &[TomlEntry]) -> Vec<String> {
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

pub(crate) fn zbus_violations(entries: &[TomlEntry]) -> Vec<String> {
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

pub(crate) fn toolchain_violations(workspace_toml: &str, toolchain_toml: &str) -> Vec<String> {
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
