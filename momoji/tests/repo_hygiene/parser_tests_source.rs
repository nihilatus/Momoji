//! Parser unit tests for source-code, ratchet, and layer guards.

use std::path::Path;

use crate::common::{find_word_occurrences, is_dedicated_test_file};
use crate::layer_guards::{mutable_global_state_violations, ui_forbidden_mut_ref_violations};
use crate::ratchets::{check_product_line_ratchet, too_many_arguments_allow_lines};
use crate::source_guards::{
    blanket_allow_violations, direct_write_violations, env_literal_violations, var_path_violations,
};

#[test]
fn word_occurrences_respect_identifier_boundaries() {
    let occ = find_word_occurrences("unsafe { } eprintln! unsafe_fn unsafe", "unsafe");
    assert_eq!(occ.len(), 2);
    assert_eq!(occ[0].line, 1);
    assert_eq!(occ[1].line, 1);
}

#[test]
fn dedicated_test_files_cover_external_unit_test_layouts() {
    let src_root = Path::new("src");
    for relative in [
        "ui/tests.rs",
        "bluetooth/service/tests.rs",
        "app/tests/mod.rs",
        "main/tests.rs",
    ] {
        assert!(
            is_dedicated_test_file(&src_root.join(relative), src_root),
            "{relative} must be recognized as a dedicated unit-test file"
        );
    }
    for relative in ["ui/mod.rs", "bluetooth/service.rs", "main.rs"] {
        assert!(
            !is_dedicated_test_file(&src_root.join(relative), src_root),
            "{relative} contains production code"
        );
    }
}

#[test]
fn var_paths_flagged_only_in_real_string_literals() {
    let bad = "fn f() {\n    let p = \"/var/log/momoji.log\";\n}\n";
    assert_eq!(
        var_path_violations(bad),
        vec![(2usize, "/var/log".to_string())]
    );
    let bad_lib = "let p = concat!(\"/var/lib\", \"/x\");\n";
    assert_eq!(var_path_violations(bad_lib).len(), 1);
    let bad_run = "fn f() {\n    let p = \"/var/run/momoji.pid\";\n}\n";
    assert_eq!(
        var_path_violations(bad_run),
        vec![(2usize, "/var/run".to_string())]
    );
    // Comments and test modules are out of scope.
    let innocuous =
        "// never write to /var/log, /var/lib, or /var/run\nlet p = \"/tmp/momoji.log\";\n";
    assert!(var_path_violations(innocuous).is_empty());
    let in_tests = "#[cfg(test)]\nmod tests {\n    fn t() { let _ = \"/var/log/x\"; let _ = \"/var/run/momoji.pid\"; }\n}\n";
    assert!(var_path_violations(in_tests).is_empty());
    // Raw string literals are still string literals.
    assert_eq!(var_path_violations("let p = r\"/var/log\";\n").len(), 1);
}

#[test]
fn env_literals_require_registration_and_central_constants() {
    let registered = ["MOMOJI_HOME"];
    let registry_entry = "pub const ENV_HOME: &str = \"MOMOJI_HOME\";\n";
    assert!(env_literal_violations(registry_entry, &registered, true).is_empty());

    let missing = "pub const ENV_NEW: &str = \"MOMOJI_NEW_FLAG\";\n";
    let violations = env_literal_violations(missing, &registered, true);
    assert_eq!(violations.len(), 1);
    assert!(violations[0].1.contains("ENV_VAR_REGISTRY"));

    let raw_consumer = "fn f() { let _ = env::var(\"MOMOJI_HOME\"); }\n";
    let violations = env_literal_violations(raw_consumer, &registered, false);
    assert_eq!(violations.len(), 1);
    assert!(violations[0].1.contains("use a sys_util constant"));

    let ignored = "// MOMOJI_HOME in a comment\n#[cfg(test)]\nmod tests { fn t() { let _ = \"MOMOJI_UNSET_TEST\"; } }\n";
    assert!(env_literal_violations(ignored, &registered, false).is_empty());
    assert!(env_literal_violations("let name = \"OTHER_FLAG\";\n", &registered, false).is_empty());
}

#[test]
fn blanket_allow_flags_inner_and_blanket_items() {
    // Any inner allow is blanket scope, even for a pinpoint lint,
    // and whitespace between `# ! [ allow (` is ignored.
    assert_eq!(blanket_allow_violations("#![allow(dead_code)]\n"), vec![1]);
    assert_eq!(
        blanket_allow_violations("# ! [ allow ( warnings ) ]\n"),
        vec![1]
    );
    // An inner blanket allow is reported once, not twice.
    assert_eq!(
        blanket_allow_violations("#![allow(warnings)]\nfn f() {}\n"),
        vec![1]
    );
    assert_eq!(
        blanket_allow_violations("fn f() {}\n#![allow(clippy::all)]\n"),
        vec![2]
    );

    // Outer blanket items, including in multi-item lists.
    assert_eq!(
        blanket_allow_violations("#[allow(warnings)]\nfn f() {}\n"),
        vec![1]
    );
    assert_eq!(
        blanket_allow_violations("#[allow(dead_code, warnings)]\nfn f() {}\n"),
        vec![1]
    );
    assert_eq!(
        blanket_allow_violations("#[allow(warnings, dead_code)]\nfn f() {}\n"),
        vec![1]
    );
    assert_eq!(
        blanket_allow_violations("#[allow(clippy::all)]\nfn f() {}\n"),
        vec![1]
    );
    assert_eq!(
        blanket_allow_violations("#[allow(clippy :: all)]\nfn f() {}\n"),
        vec![1]
    );
    // Multi-line lists are still a single attribute.
    assert_eq!(
        blanket_allow_violations("#[allow(\n    dead_code,\n    warnings\n)]\nfn f() {}\n"),
        vec![1]
    );

    // Nested inside cfg_attr.
    assert_eq!(
        blanket_allow_violations("#[cfg_attr(not(test), allow(clippy::all))]\nfn f() {}\n"),
        vec![1]
    );
    assert_eq!(
        blanket_allow_violations("#[cfg_attr(test, allow(warnings))]\nfn f() {}\n"),
        vec![1]
    );
}

#[test]
fn blanket_allow_permits_pinpoint_allows_and_masked_code() {
    // Pinpoint outer allows are legitimate.
    assert!(
        blanket_allow_violations("#[allow(clippy::too_many_arguments)]\nfn f() {}\n").is_empty()
    );
    assert!(blanket_allow_violations("#[allow(clippy::unnecessary_cast)]\nfn f() {}\n").is_empty());
    assert!(blanket_allow_violations("#[allow(dead_code)]\nfn f() {}\n").is_empty());
    assert!(blanket_allow_violations(
        "#[cfg_attr(not(test), allow(clippy::drop_non_drop))]\nfn f() {}\n"
    )
    .is_empty());
    // Token boundaries: longer identifiers are not blanket items.
    assert!(blanket_allow_violations("#[allow(clippy::alloy)]\nfn f() {}\n").is_empty());
    assert!(blanket_allow_violations("#[allow(warnings_count)]\nfn f() {}\n").is_empty());

    // Comments, string literals, and test modules are masked out.
    let innocuous = "// #![allow(warnings)]\nlet s = \"#[allow(clippy::all)]\";\n";
    assert!(blanket_allow_violations(innocuous).is_empty());
    let in_tests = "#[cfg(test)]\nmod tests {\n    #![allow(warnings)]\n    fn t() {}\n}\n";
    assert!(blanket_allow_violations(in_tests).is_empty());
}

#[test]
fn direct_write_scan_flags_unguarded_apis() {
    let bad = "fn f() -> std::io::Result<()> {\n    std::fs::write(\"a\", b\"x\")?;\n    let _ = File::create(\"b\")?;\n    let _ = File::create_new(\"b2\")?;\n    let _ = File::options();\n    let _ = OpenOptions::new().write(true).open(\"c\")?;\n    fs::rename(\"d\", \"e\")?;\n    fs::copy(\"f\", \"g\")?;\n    file.sync_all()?;\n    file.sync_data()?;\n    Ok(())\n}\n";
    let violations = direct_write_violations(bad);
    let needles: Vec<&str> = violations.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(
        needles,
        vec![
            "fs::write(",
            "File::create(",
            "File::create_new(",
            "File::options(",
            "OpenOptions::new(",
            "fs::rename(",
            "fs::copy(",
            ".sync_all(",
            ".sync_data(",
        ]
    );
    assert_eq!(violations[0].0, 2);
}

#[test]
fn direct_write_scan_permits_atomic_helpers_and_masked_code() {
    // The sys_util helper spellings and read-only opens are not
    // direct-write needles.
    let clean = "fn f() -> std::io::Result<()> {\n    write_atomic_with(p, |f| f.write_all(b\"x\"))?;\n    let _ = File::open(\"x\")?;\n    let _ = std::fs::read(\"x\")?;\n    sync_dir(p)?;\n    sync_file_data(&file)?;\n    Ok(())\n}\n";
    assert!(direct_write_violations(clean).is_empty());
    // Identifier boundaries: `myfs::write(` is a different path head.
    assert!(direct_write_violations("fn f() { myfs::write(\"x\", b\"y\"); }\n").is_empty());
    // Comments, string literals, and test modules are masked out.
    let innocuous =
        "// fs::write(\"x\", b\"y\") and file.sync_all()?;\nlet s = \"File::create(\";\n";
    assert!(direct_write_violations(innocuous).is_empty());
    let in_tests =
        "#[cfg(test)]\nmod tests {\n    fn t() { let _ = std::fs::write(\"x\", b\"y\"); }\n}\n";
    assert!(direct_write_violations(in_tests).is_empty());
}

#[test]
fn item_level_cfg_test_items_are_masked_across_guards() {
    let source = "\
#[cfg(test)]
pub fn helper() {
    let _ = std::fs::write(\"x\", b\"y\");
}
#[cfg(test)]
#[allow(warnings)]
fn warn_ok() {}
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
fn many_args_ok(a: u8, b: u8, c: u8, d: u8, e: u8, f: u8, g: u8, h: u8) {
    let _ = (a, b, c, d, e, f, g, h);
}
#[cfg(test)]
thread_local! {
    static TEST_TLS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
";
    assert!(direct_write_violations(source).is_empty());
    assert!(blanket_allow_violations(source).is_empty());
    assert!(too_many_arguments_allow_lines(source).is_empty());
    assert!(mutable_global_state_violations(source).is_empty());
}

#[test]
fn too_many_arguments_scan_handles_allow_expect_multi_and_cfg_attr() {
    let source = "\
#[allow(clippy::too_many_arguments)]
fn a() {}
#[allow(dead_code, clippy :: too_many_arguments)]
fn b() {}
#[expect(clippy::too_many_arguments, reason = \"legacy\")]
fn c() {}
#[cfg_attr(not(test), allow(clippy::too_many_arguments))]
fn d() {}
// #[allow(clippy::too_many_arguments)]
let s = \"#[allow(clippy::too_many_arguments)]\";
#[cfg(test)]
impl Dummy {
    #[allow(clippy::too_many_arguments)]
    fn e(&self) {}
}
";
    assert_eq!(too_many_arguments_allow_lines(source), vec![1, 3, 5, 7]);
}

#[test]
fn mutable_global_state_scan_flags_mutables_and_allows_readonly_oncelock() {
    let bad = "\
thread_local! {
    static BUF: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}
static mut COUNT: usize = 0;
static LOCK: std::sync::OnceLock<std::sync::Mutex<u32>> = std::sync::OnceLock::new();
static FLAG: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
";
    let violations = mutable_global_state_violations(bad);
    assert_eq!(violations.len(), 4, "{violations:?}");
    assert_eq!(violations[0], (1, "thread_local!".to_string()));
    assert_eq!(violations[1], (4, "static mut".to_string()));
    assert!(violations[2].1.contains("Mutex"), "{violations:?}");
    assert!(violations[3].1.contains("AtomicBool"), "{violations:?}");

    let clean = "\
static PERF_DEBUG: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static LABELS: &[&'static str] = &[\"a\"];
fn f<'a>(s: &'static mut str) -> &'static str { let _ = s; \"ok\" }
#[cfg(test)]
static mut TEST_ONLY: usize = 0;
";
    assert!(mutable_global_state_violations(clean).is_empty());
}

#[test]
fn ui_forbidden_mut_ref_scan_flags_plain_lifetime_and_qualified_refs() {
    let bad = "\
fn a(v: &mut WriterViewport) {}
fn b<'a>(c: &'a mut crate::writer::PaneLayoutCache) {}
fn c(buf: &mut super::WriterDocumentBuffer) {}
fn d(ime: &mut JapaneseImeController, repo: &mut DraftRepository) {}
";
    let hits = ui_forbidden_mut_ref_violations(bad);
    assert_eq!(
        hits,
        vec![
            (1, "&mut WriterViewport".to_string()),
            (2, "&mut PaneLayoutCache".to_string()),
            (3, "&mut WriterDocumentBuffer".to_string()),
            (4, "&mut JapaneseImeController".to_string()),
            (4, "&mut DraftRepository".to_string()),
        ]
    );

    let clean = "\
fn ok(canvas: &mut GrayCanvas, fonts: &mut SwashFontEngine, vp: &WriterViewport, cache: &PaneLayoutCache) {}
// &mut WriterViewport in comment
#[cfg(test)]
fn t(v: &mut WriterViewport) {}
";
    assert!(ui_forbidden_mut_ref_violations(clean).is_empty());
}

#[test]
fn ui_forbidden_mut_ref_scan_flags_inline_diff_cache() {
    let bad = "\
fn a(cache: &mut InlineDiffCache) {}
fn b<'a>(cache: &'a mut crate::writer::InlineDiffCache) {}
";
    assert_eq!(
        ui_forbidden_mut_ref_violations(bad),
        vec![
            (1, "&mut InlineDiffCache".to_string()),
            (2, "&mut InlineDiffCache".to_string()),
        ]
    );

    let clean = "fn ok(cache: &InlineDiffCache) {}\n";
    assert!(ui_forbidden_mut_ref_violations(clean).is_empty());
}

#[test]
fn ui_forbidden_mut_ref_scan_flags_ime_engine_trait_objects() {
    let bad = "\
fn a(ime: &mut ImeEngine) {}
fn b(ime: &mut dyn ImeEngine) {}
fn c<'a>(ime: &'a mut dyn crate::kernel::ImeEngine) {}
fn d(ime: &mut (dyn ImeEngine + Send)) {}
fn e(ime: &mut impl ImeEngine) {}
";
    assert_eq!(
        ui_forbidden_mut_ref_violations(bad),
        vec![
            (1, "&mut ImeEngine".to_string()),
            (2, "&mut ImeEngine".to_string()),
            (3, "&mut ImeEngine".to_string()),
            (4, "&mut ImeEngine".to_string()),
            (5, "&mut ImeEngine".to_string()),
        ]
    );

    let clean = "fn ok(ime: &dyn ImeEngine) {}\n";
    assert!(ui_forbidden_mut_ref_violations(clean).is_empty());
}

#[test]
fn product_line_ratchet_flags_over_cap_and_stale_entries() {
    let base = std::env::temp_dir().join(format!(
        "momoji_ratchet_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("too_big.rs"), "fn a() {}\nfn b() {}\nfn c() {}\n").unwrap();
    std::fs::write(base.join("shrunk.rs"), "fn a() {}\n").unwrap();
    let violations = check_product_line_ratchet(&base, 2, &[("shrunk.rs", 5), ("missing.rs", 10)]);
    let _ = std::fs::remove_dir_all(&base);
    assert!(
        violations
            .iter()
            .any(|v| v.contains("too_big.rs") && v.contains("應拆分為子模組")),
        "{violations:?}"
    );
    assert!(
        violations
            .iter()
            .any(|v| v.contains("shrunk.rs") && v.contains("stale entry")),
        "{violations:?}"
    );
    assert!(
        violations
            .iter()
            .any(|v| v.contains("missing.rs") && v.contains("stale entry")),
        "{violations:?}"
    );
}
