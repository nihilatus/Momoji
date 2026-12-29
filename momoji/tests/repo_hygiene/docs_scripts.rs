//! Checks 4, 8, 9, 10, 11 + launcher chains: Markdown links/paths, CI triggers,
//! Kobo launch preflight chains, Linux-only guard, and doc size budgets.

use crate::common::{assert_no_violations, read_text_file, workspace_root};
use crate::file_hygiene::collect_workspace_files;
use std::collections::HashSet;
use std::fs;
use std::path::Path;

pub(crate) fn strip_html_comments(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '<'
            && i + 3 < chars.len()
            && chars[i + 1] == '!'
            && chars[i + 2] == '-'
            && chars[i + 3] == '-'
        {
            // Consume the opening `<!--`, then everything through the
            // closing `-->` (or EOF), preserving newlines. All three
            // characters of `-->` are blanked and skipped together so
            // no `->` residue survives into the scanned text.
            out.extend(std::iter::repeat_n(' ', 4));
            i += 4;
            while i < chars.len() {
                if chars[i] == '-'
                    && i + 2 < chars.len()
                    && chars[i + 1] == '-'
                    && chars[i + 2] == '>'
                {
                    out.extend(std::iter::repeat_n(' ', 3));
                    i += 3;
                    break;
                }
                out.push(if chars[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out.into_iter().collect()
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or_default();
            if let Ok(value) = u8::from_str_radix(hex, 16) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_link_destination(raw: &str) -> String {
    let raw = raw.trim();
    if let Some(rest) = raw.strip_prefix('<') {
        if let Some(end) = rest.find('>') {
            return rest[..end].to_string();
        }
        return rest.to_string();
    }
    raw.split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string()
}

pub(crate) fn relative_markdown_target(destination: &str) -> Option<String> {
    let lower = destination.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || destination.starts_with('#')
        || destination.starts_with("//")
    {
        return None;
    }
    let path = destination.split('#').next().unwrap_or_default();
    if path.is_empty() {
        return None;
    }
    Some(percent_decode(path))
}

/// Extract `(destination, 1-based line)` for every Markdown link
/// `[text](destination)`, skipping fenced code blocks, HTML comments, and
/// inline code spans (`` `...` `` / `` ``...`` ``). Destinations are raw
/// (external URLs included); callers classify them.
fn extract_markdown_link_destinations(content: &str) -> Vec<(String, Option<String>, usize)> {
    let without_comments = strip_html_comments(content);
    let mut links = Vec::new();
    let mut in_fence = false;
    for (index, line) in without_comments.lines().enumerate() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let bytes = line.as_bytes();
        let mut cursor = 0usize;
        while cursor < line.len() {
            let link_at = line[cursor..].find("](").map(|rel| cursor + rel);
            let tick_at = line[cursor..].find('`').map(|rel| cursor + rel);
            // Skip an inline code span that starts before the next link:
            // count the opening backtick run, then find a closing run of
            // exactly the same length. An unclosed run is literal text,
            // so scanning resumes right after it.
            if let Some(tick) = tick_at {
                if link_at.is_none_or(|link| tick < link) {
                    let mut run_end = tick;
                    while run_end < bytes.len() && bytes[run_end] == b'`' {
                        run_end += 1;
                    }
                    let run_len = run_end - tick;
                    let mut scan = run_end;
                    let mut span_end: Option<usize> = None;
                    while scan < bytes.len() {
                        let Some(rel) = line[scan..].find('`') else {
                            break;
                        };
                        let close_start = scan + rel;
                        let mut close_end = close_start;
                        while close_end < bytes.len() && bytes[close_end] == b'`' {
                            close_end += 1;
                        }
                        if close_end - close_start == run_len {
                            span_end = Some(close_end);
                            break;
                        }
                        scan = close_end;
                    }
                    cursor = span_end.unwrap_or(run_end);
                    continue;
                }
            }
            let Some(link) = link_at else {
                break;
            };
            let dest_start = link + 2;
            let Some(close_rel) = line[dest_start..].find(')') else {
                break;
            };
            let dest_end = dest_start + close_rel;
            let destination = parse_link_destination(&line[dest_start..dest_end]);
            let fragment = destination
                .split_once('#')
                .and_then(|(_, f)| (!f.is_empty()).then(|| percent_decode(f)));
            links.push((destination, fragment, index + 1));
            cursor = dest_end + 1;
        }
    }
    links
}

pub(crate) fn extract_markdown_relative_links(content: &str) -> Vec<(String, usize)> {
    extract_markdown_link_destinations(content)
        .into_iter()
        .filter_map(|(d, _, l)| relative_markdown_target(&d).map(|t| (t, l)))
        .collect()
}

pub(crate) fn heading_slugs(content: &str) -> HashSet<String> {
    let stripped = strip_html_comments(content);
    let (mut slugs, mut in_fence) = (HashSet::new(), false);
    for line in stripped.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let Some(h) = line.trim_start().strip_prefix('#') else {
            continue;
        };
        let heading = h.trim_start_matches('#').trim();
        let mut slug: String = heading
            .chars()
            .flat_map(|c| c.to_lowercase())
            .map(|c| if c == ' ' { '-' } else { c })
            .filter(|&c| c.is_alphanumeric() || c == '_' || c == '-')
            .collect();
        let (base, mut n) = (slug.clone(), 0);
        while slugs.contains(&slug) {
            n += 1;
            slug = format!("{base}-{n}");
        }
        slugs.insert(slug);
    }
    slugs
}

fn extract_repo_path_candidates(content: &str) -> Vec<(String, usize)> {
    let stripped = strip_html_comments(content);
    let mut out = Vec::new();
    for (index, line) in stripped.lines().enumerate() {
        for t in
            line.split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/' | '.')))
        {
            let t = t.trim_end_matches('.');
            if ["momoji", "xtask", "docs", ".github"]
                .contains(&t.split('/').next().unwrap_or_default())
            {
                out.push((t.to_string(), index + 1));
            }
        }
    }
    out
}

fn broken_ref(file: &Path, line: usize, kind: &str, what: &str, resolved: &Path) -> String {
    let mut s = file.display().to_string();
    s.push_str(&format!(
        ":{line}: broken {kind} `{what}` ({})",
        resolved.display()
    ));
    s
}

#[test]
fn markdown_links_fragments_and_paths_resolve() {
    let root = workspace_root();
    let (files, _) = collect_workspace_files(&root);
    let (mut violations, mut scanned) = (Vec::new(), 0);
    for file in files.iter().filter(|f| {
        f.file_name()
            .is_some_and(|n| n == "AGENTS.md" || n == "README.md")
            || (f.starts_with(root.join("docs")) && f.extension().is_some_and(|e| e == "md"))
    }) {
        scanned += 1;
        let content = match fs::read_to_string(file) {
            Ok(c) => c,
            Err(e) => panic!("cannot read {}: {e}", file.display()),
        };
        let Some(dir) = file.parent() else { continue };
        for (destination, fragment, line_no) in extract_markdown_link_destinations(&content) {
            if let Some(target) = relative_markdown_target(&destination) {
                let resolved = dir.join(&target);
                if !resolved.exists() {
                    violations.push(broken_ref(file, line_no, "link", &target, &resolved));
                }
            }
            let Some(fragment) = fragment else { continue };
            let tf = match destination.split('#').next() {
                Some("") | None => file.clone(),
                Some(p) => dir.join(percent_decode(p)),
            };
            if !tf.exists() || !tf.extension().is_some_and(|e| e == "md") {
                continue;
            }
            let slugs = fs::read_to_string(&tf)
                .map(|c| heading_slugs(&c))
                .unwrap_or_default();
            if !slugs.contains(&fragment) {
                violations.push(broken_ref(file, line_no, "anchor", &fragment, &tf));
            }
        }
        for (token, line_no) in extract_repo_path_candidates(&content) {
            let resolved = root.join(&token);
            if !resolved.exists() {
                violations.push(broken_ref(file, line_no, "repo path", &token, &resolved));
            }
        }
    }
    assert!(scanned > 0, "no scanned Markdown files found");
    assert_no_violations("Markdown links, fragments, and repo paths", &violations);
}

#[test]
fn ci_triggers_for_documentation_and_llm_context_changes() {
    let workflow = read_text_file(&workspace_root().join(".github/workflows/build-kobo.yml"));
    let (push, after_push) = workflow
        .split_once("  push:\n")
        .and_then(|(_, tail)| tail.split_once("  pull_request:\n"))
        .expect("workflow must contain push and pull_request triggers");
    let (pull_request, _) = after_push
        .split_once("  workflow_dispatch:")
        .expect("workflow must contain workflow_dispatch after pull_request");

    for (event, paths) in [("push", push), ("pull_request", pull_request)] {
        for required in ["README.md", "AGENTS.md", "docs/**", "pack_for_llm.py"] {
            let entry = format!("- \"{required}\"");
            assert!(
                paths.lines().any(|line| line.trim() == entry.as_str()),
                "{event} path filters must include `{required}`"
            );
        }
        assert!(
            !paths
                .lines()
                .any(|line| line.trim() == "- \"!**/AGENTS.md\""),
            "{event} path filters must not exclude the root AGENTS.md"
        );
        for line in paths.lines() {
            let Some(entry) = line.trim().strip_prefix("- ") else {
                continue;
            };
            let entry = entry.trim();
            let value = entry
                .strip_prefix('"')
                .and_then(|s| s.strip_suffix('"'))
                .or_else(|| entry.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                .unwrap_or(entry);
            assert!(
                !(value.starts_with('!') && value.ends_with("AGENTS.md")),
                "{event} path filters must not exclude any AGENTS.md file via `{value}`"
            );
        }
    }
}

#[test]
fn kobo_launch_chains_gate_takeover_on_required_assets() {
    let root = workspace_root();
    let config = read_text_file(&root.join("momoji/scripts/nickelmenu_config"));
    let normal = config
        .split_once("menu_item :main :Momoji :")
        .and_then(|(_, tail)| tail.split_once("\nmenu_item :main :"))
        .expect("Momoji menu chain must exist")
        .0;
    let debug = config
        .split_once("menu_item :main :Momoji Debug :")
        .and_then(|(_, tail)| tail.split_once("\nmenu_item :main :"))
        .expect("Momoji Debug menu chain must exist")
        .0;

    for (name, section) in [("Momoji", normal), ("Momoji Debug", debug)] {
        let preflight = section
            .find("cmd_output :9000:quiet:/bin/sh /mnt/onboard/.adds/momoji/start_momoji.sh --check-assets")
            .unwrap_or_else(|| panic!("{name} must start with quiet asset preflight"));
        let launch = section
            .find("chain_success :cmd_spawn")
            .unwrap_or_else(|| panic!("{name} must spawn its launcher only after preflight"));
        let help = section
            .find("chain_failure :cmd_output :9000:/bin/sh /mnt/onboard/.adds/momoji/start_momoji.sh --show-asset-help")
            .unwrap_or_else(|| panic!("{name} must show asset help on failure"));
        assert!(preflight < launch && launch < help, "{name} chain order");
    }
    assert!(
        debug.contains("start_momoji.sh --debug"),
        "Momoji Debug must invoke start_momoji.sh --debug"
    );

    let start = read_text_file(&root.join("momoji/scripts/start_momoji.sh"));
    let debug_mode = start
        .find("--debug)")
        .expect("start_momoji.sh must support --debug");
    let direct_guard = start
        .find("if ! check_assets; then")
        .expect("direct launcher must repeat preflight");
    let wifi_shutdown = start
        .find("\ndisable_wifi\n")
        .expect("launcher Wi-Fi shutdown call must exist");
    let nickel_stop = start
        .find("\nstop_native\n")
        .expect("launcher Nickel stop call must exist");
    let reboot_trap = start
        .find("trap 'APP_RC=$?; finish' EXIT")
        .expect("launcher reboot trap must exist");
    assert!(debug_mode < direct_guard);
    assert!(direct_guard < wifi_shutdown && direct_guard < nickel_stop);
    assert!(direct_guard < reboot_trap);
    assert!(
        start.contains("count_live_procs wmt_launcher"),
        "start_momoji.sh must guard /dev/wmtWifi against duplicate wmt_launcher"
    );
    for required in [
        "momoji-release",
        "momoji-update",
        ".adds/momoji/drafts/",
        ".adds/momoji/dict/user_dict.tsv",
        ".adds/momoji/dict/learned_freq.tsv",
        ".adds/momoji/dict/learned_bigram.tsv",
    ] {
        assert!(
            start.contains(required),
            "asset help must contain {required}"
        );
    }

    let debug_script = read_text_file(&root.join("momoji/scripts/debug_momoji.sh"));
    assert!(
        debug_script.contains("exec /bin/sh \"$MOMOJI_DIR/start_momoji.sh\" --debug"),
        "debug_momoji.sh must delegate directly to start_momoji.sh --debug"
    );
    for forbidden in ["disable_wifi", "stop_native", "killall", "/dev/wmtWifi"] {
        assert!(
            !debug_script.contains(forbidden),
            "debug_momoji.sh shim must not duplicate takeover logic ({forbidden})"
        );
    }
}

#[test]
fn lib_rs_keeps_linux_only_compile_guard() {
    let content = fs::read_to_string(workspace_root().join("momoji/src/lib.rs"))
        .expect("momoji/src/lib.rs must be readable");
    assert!(
        content.contains("#[cfg(not(target_os = \"linux\"))]")
            && content.contains("compile_error!")
    );
}

// ---------------------------------------------------------------------------
// 11. Root AGENTS.md & developer-map.md size budgets
// ---------------------------------------------------------------------------

/// Root `AGENTS.md` is loaded into every AI session, so it is capped to keep
/// cross-module red lines from being diluted by module-specific detail.
/// Raising this value is a maintainer decision (root `AGENTS.md` §6).
const ROOT_AGENTS_MD_MAX_BYTES: usize = 8192;

#[test]
fn root_agents_md_within_size_budget() {
    let path = workspace_root().join("AGENTS.md");
    let len = read_text_file(&path).len();
    assert!(
        len <= ROOT_AGENTS_MD_MAX_BYTES,
        "{} is {len} bytes, over the {ROOT_AGENTS_MD_MAX_BYTES}-byte budget. \
         Do not raise the budget to make this pass: move module-specific or \
         test-enforced detail to its single home (module AGENTS.md, a doc comment \
         at the point of use, or a test assertion message) per root AGENTS.md §6.",
        path.display()
    );
}

/// `docs/developer-map.md` is a high-level navigation map packed into LLM
/// context, so it is capped to keep it from turning into a symbol catalog
/// or refactoring changelog. Raising this value is a maintainer decision.
const DEVELOPER_MAP_MAX_BYTES: usize = 24 * 1024;

#[test]
fn developer_map_within_size_budget() {
    let path = workspace_root().join("docs/developer-map.md");
    let len = read_text_file(&path).len();
    assert!(
        len <= DEVELOPER_MAP_MAX_BYTES,
        "{} is {len} bytes, over the {DEVELOPER_MAP_MAX_BYTES}-byte budget. \
         Do not raise the budget to make this pass: keep only module \
         responsibilities, call paths, and entry points here, and move \
         symbol catalogs or implementation details to module `//!` headers, \
         submodule AGENTS.md, or SSOT.",
        path.display()
    );
}
