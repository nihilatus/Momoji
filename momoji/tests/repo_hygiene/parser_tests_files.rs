//! Parser unit tests for dependency, toolchain, file-hygiene, and Markdown guards.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::common::relative_path_components;
use crate::deps_toolchain::{
    direct_dependency_violations, parse_toml_section_entries, toolchain_violations, zbus_violations,
};
use crate::docs_scripts::{
    extract_markdown_relative_links, heading_slugs, relative_markdown_target, strip_html_comments,
};
use crate::file_hygiene::{
    case_collision_violations, filename_violation_reasons, is_reserved_device_name,
    relative_path_name_violations, text_hygiene_violations,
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
    assert!(zbus_violations(&parse(
        "{ version = \"5\", default-features = true, features = [\"async-io\", \"blocking-api\"] }"
    ))
    .iter()
    .any(|v| v.contains("default-features")));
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
    let target_keys = "[target.'cfg(target_os = \"linux\")'.dependencies]\nrusqlite = \"0.31\"\n";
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
fn filename_helpers_flag_reserved_and_forbidden_names() {
    assert!(is_reserved_device_name("CON"));
    assert!(is_reserved_device_name("con.txt"));
    assert!(is_reserved_device_name("COM1.log"));
    assert!(is_reserved_device_name("lpt9"));
    assert!(!is_reserved_device_name("console.rs"));
    assert!(!is_reserved_device_name("com10.rs"));
    assert!(!is_reserved_device_name("auxiliary.md"));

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
    assert!(relative_path_name_violations(Path::new("/repo"), Path::new("a/b/c.rs")).is_empty());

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
    let trailing_dir = relative_path_name_violations(root, Path::new("src/trailing. /helper.rs"));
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
fn text_hygiene_flags_bom_and_crlf_without_exemptions() {
    let txt = Path::new("notes.txt");
    assert!(text_hygiene_violations(txt, b"hello\n").is_empty());
    assert_eq!(text_hygiene_violations(txt, b"\xef\xbb\xbfhello").len(), 1);
    assert_eq!(text_hygiene_violations(txt, b"hello\r\nworld").len(), 1);
    // No file type is exempt from LF: Windows batch/script files are
    // not part of this Linux-only workspace.
    let bat = Path::new("run.bat");
    assert_eq!(text_hygiene_violations(bat, b"echo hi\r\n").len(), 1);
    let ps1 = Path::new("run.ps1");
    assert_eq!(text_hygiene_violations(ps1, b"echo hi\r\n").len(), 1);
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
fn heading_slugs_cover_existing_anchors_and_duplicates() {
    // Real-world anchors (incl. the double-hyphen cases), CJK-safe
    // lowering, duplicate suffixes, and fenced `#` lines ignored.
    let slugs = heading_slugs("## 2. Bluetooth Architecture (MTK Bluedroid over System D-Bus)\n## 3. Input / `evdev` & Virtual Input Nodes\n## 4. Display, Frontlight, Power & Suspend\n## Dup\n## Dup\n```\n# Dup\n```\n");
    assert!(
        slugs.contains("2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus")
            && slugs.contains("3-input--evdev--virtual-input-nodes")
            && slugs.contains("4-display-frontlight-power--suspend")
            && slugs.contains("dup-1")
            && !slugs.contains("dup-2")
    );
}
