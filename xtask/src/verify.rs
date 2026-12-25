//! Single verification entry point: `cargo xtask verify`.
//!
//! Modes:
//! - `--fast` (default for bare `cargo xtask verify`): formatting, type check,
//!   clippy with `-D warnings` (zero-warning hard gate) on the host plus, for
//!   `momoji`, cross-target Clippy (`-D warnings`) for
//!   `x86_64-unknown-linux-gnu` and `armv7-unknown-linux-musleabihf`
//!   (skipping whichever target is the current host), the
//!   `arch_deps` / `repo_hygiene` guard tests, and a normal-dependency tree
//!   ban check. It does **not** run general workspace/unit tests, packer
//!   tests, or the simulator.
//! - `--host`: `--fast` plus the workspace tests with real assets required
//!   (`MOMOJI_REQUIRE_REAL_ASSETS=1`), the Python LLM context packer tests,
//!   and the real-assets simulator. Requires preparing assets beforehand
//!   (`cargo run --release -p xtask -- prepare-assets`); `--fast` remains
//!   the asset-free inner loop.
//! - `--ci`: the same real-assets-required gate as `--host`, run by GitHub CI.
//!
//! Direct `cargo test --workspace` also requires preparing assets beforehand
//! (`cargo run --release -p xtask -- prepare-assets`); otherwise real-asset
//! tests panic by design (unless `MOMOJI_REQUIRE_REAL_ASSETS=0` is explicitly
//! set for partial tests).
//!
//! Successful runs end with an explicit coverage report. In particular, `--fast`
//! marks general workspace tests, real assets, packer tests, and the simulator
//! as not run/checked so a fast pass cannot be mistaken for full verification.
//!
//! This header is the SSOT for verification tiers; root `AGENTS.md` §2 and
//! `docs/developer-map.md` §5 link here instead of restating it.
//!
//! Policy (maintainer-decided):
//! - Use `--fast` for the inner loop / pre-commit only. Final testing and
//!   handoff (including cloud AI sessions) MUST run `prepare-assets` (download
//!   is authorized) and then `--host`; a `--fast` pass alone is never "done".
//!   GitHub Actions runs `--ci`; cloud AI does not substitute for it with
//!   `--fast`. Outside that, do not download font/dictionary assets, compile
//!   the Mozc dictionary, or cross-compile ARMv7 locally unless explicitly
//!   requested.
//! - Report only the coverage that actually ran. Apart from the
//!   `arch_deps` / `repo_hygiene` guard tests, `--fast` does not run the
//!   general workspace suite, packer tests, or simulator.
//! - Direct `cargo test --workspace` requires real assets by default
//!   (`MOMOJI_REQUIRE_REAL_ASSETS` unset or true). Only an explicit false
//!   value opts into partial tests, which must be reported as partial; any
//!   invalid value fails instead of skipping (see `docs/environment.md` and
//!   `sys_util::real_assets_required_for_tests`).
//!
//! All hosts are Linux: local WSL2, cloud AI Linux, and GitHub Actions
//! Ubuntu (Bash). All cargo invocations go through
//! `std::process::Command` using the `CARGO` environment variable
//! (default `cargo`), so no shell syntax is assumed.

use momoji::sys_util::ENV_REQUIRE_REAL_ASSETS;
use std::env;
use std::ffi::OsString;
use std::process::Command;

const BANNED_TREE_CRATES: [&str; 9] = [
    "tokio",
    "serde",
    "clap",
    "anyhow",
    "tracing",
    "libdbus-sys",
    "freetype-sys",
    "openssl-sys",
    "rusqlite",
];

/// Crates that the approved `zbus` stack itself pulls in transitively
/// (`zvariant` / `zbus_names` / `ordered-stream` depend on `serde`, and
/// `zbus` depends on `tracing`) even with the mandated
/// `default-features = false` + `async-io`/`blocking-api` configuration.
/// A literal full-tree ban on these two would therefore fail on the
/// current, approved dependency graph. They are exempt only at
/// transitive depth: adding either as a direct `momoji` dependency is
/// still caught by the depth-1 tree check below and by the
/// `repo_hygiene` direct-dependency allowlist. Every other banned crate
/// (notably `tokio`, which a `zbus` default-features regression would
/// introduce) fails the check at any depth.
const TRANSITIVE_ALLOWED_VIA_ZBUS: [&str; 2] = ["serde", "tracing"];

/// Linux targets cross-checked with Clippy for `momoji` in addition to
/// the host workspace Clippy run. An `x86_64-unknown-linux-gnu` host
/// skips its own entry (see `cross_clippy_targets_for_host`) and only
/// adds the other target; any other Linux host runs both.
const CROSS_CLIPPY_TARGETS: [&str; 2] =
    ["x86_64-unknown-linux-gnu", "armv7-unknown-linux-musleabihf"];

/// Pure host filter: the cross Clippy targets still to run when the
/// current host target is `host_target`. A host matching neither entry
/// runs both; a host matching one entry runs only the other, avoiding
/// a duplicate of the host Clippy pass.
fn cross_clippy_targets_for_host(host_target: &str) -> Vec<&'static str> {
    CROSS_CLIPPY_TARGETS
        .iter()
        .copied()
        .filter(|target| *target != host_target)
        .collect()
}

/// Best-effort host target triple derived from `cfg!`. Recognizes the
/// two cross Clippy targets; any other host falls back to `""`, which
/// matches neither entry so both cross runs still execute.
fn host_target_triple() -> &'static str {
    if cfg!(all(
        target_arch = "x86_64",
        target_os = "linux",
        target_env = "gnu"
    )) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(
        target_arch = "arm",
        target_os = "linux",
        target_env = "musl"
    )) {
        "armv7-unknown-linux-musleabihf"
    } else {
        ""
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VerifyMode {
    Fast,
    Host,
    Ci,
}

impl VerifyMode {
    fn label(self) -> &'static str {
        match self {
            VerifyMode::Fast => "--fast",
            VerifyMode::Host => "--host",
            VerifyMode::Ci => "--ci",
        }
    }

    fn runs_host_tiers(self) -> bool {
        matches!(self, VerifyMode::Host | VerifyMode::Ci)
    }
}

fn coverage_report(mode: VerifyMode) -> String {
    let full = mode.runs_host_tiers();
    let run_status = if full { "PASS" } else { "NOT_RUN" };
    let asset_status = if full { "PASS" } else { "NOT_CHECKED" };
    format!(
        "[xtask verify] coverage:\n  format/clippy/architecture/repo-hygiene/tree-ban = PASS\n  general-workspace-tests = {run_status}\n  real-assets = {asset_status}\n  packer-tests = {run_status}\n  simulator = {run_status}"
    )
}

pub fn run_cli(args: &[String]) {
    if let Err(code) = run_cli_inner(args) {
        std::process::exit(code);
    }
}

fn print_verify_help() {
    eprintln!("Usage:");
    eprintln!(
        "  cargo xtask verify [--fast]   Default mode: formatting, Clippy, arch_deps/repo_hygiene guards, tree ban only"
    );
    eprintln!(
        "                                (does NOT run general workspace/unit tests, packer tests, or the simulator)"
    );
    eprintln!(
        "  cargo xtask verify --host     --fast + real-asset workspace/packer tests + real-asset simulator"
    );
    eprintln!(
        "  cargo xtask verify --ci       --fast + real-asset workspace/packer tests + real-asset simulator"
    );
    eprintln!();
    eprintln!("Prerequisites:");
    eprintln!("  Run `cargo run --release -p xtask -- prepare-assets` before `--host`, `--ci`,");
    eprintln!("  or direct `cargo test --workspace`; otherwise real-asset tests panic by design");
    eprintln!("  (unless `{ENV_REQUIRE_REAL_ASSETS}=0` is explicitly set for partial tests).");
    eprintln!();
    eprintln!("Options:");
    eprintln!("  -h, --help                    Show this help");
}

fn run_cli_inner(args: &[String]) -> Result<(), i32> {
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print_verify_help();
        return Ok(());
    }
    let mode = match parse_mode(args) {
        Ok(mode) => mode,
        Err(message) => {
            eprintln!("[xtask verify] {message}");
            print_verify_help();
            return Err(1);
        }
    };
    println!(
        "[xtask verify] mode={} cargo={}",
        mode.label(),
        cargo_program().to_string_lossy()
    );
    if let Err(message) = run_steps(mode) {
        eprintln!("[xtask verify] FAILED: {message}");
        return Err(1);
    }
    println!("[xtask verify] OK ({})", mode.label());
    println!("{}", coverage_report(mode));
    Ok(())
}

fn parse_mode(args: &[String]) -> Result<VerifyMode, String> {
    let mut host = false;
    let mut ci = false;
    for arg in args {
        match arg.as_str() {
            "--fast" | "--help" | "-h" => {}
            "--host" => host = true,
            "--ci" => ci = true,
            other => return Err(format!("unknown argument `{other}`")),
        }
    }
    if host && ci {
        return Err("`--host` and `--ci` are mutually exclusive".to_string());
    }
    Ok(if ci {
        VerifyMode::Ci
    } else if host {
        VerifyMode::Host
    } else {
        VerifyMode::Fast
    })
}

fn cargo_program() -> OsString {
    env::var_os("CARGO").unwrap_or_else(|| OsString::from("cargo"))
}

fn run_step(label: &str, args: &[&str]) -> Result<(), String> {
    let cargo = cargo_program();
    println!(
        "[xtask verify] {label}: {} {}",
        cargo.to_string_lossy(),
        args.join(" ")
    );
    match Command::new(&cargo).args(args).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("`{label}` failed with {status}")),
        Err(err) => Err(format!("`{label}` could not be started: {err}")),
    }
}

fn run_packer_tests() -> Result<(), String> {
    let args = ["-B", "-m", "unittest", "tests/test_pack_for_llm.py"];
    println!(
        "[xtask verify] LLM context packer tests: python3 {}",
        args.join(" ")
    );
    match Command::new("python3").args(args).status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("`LLM context packer tests` failed with {status}")),
        Err(err) => Err(format!(
            "`LLM context packer tests` could not be started with `python3`: {err}"
        )),
    }
}

fn run_workspace_tests_with_real_assets() -> Result<(), String> {
    let cargo = cargo_program();
    println!(
        "[xtask verify] workspace tests (real assets required): {} {}=1 test --workspace",
        cargo.to_string_lossy(),
        ENV_REQUIRE_REAL_ASSETS
    );
    match Command::new(&cargo)
        .args(["test", "--workspace"])
        .env(ENV_REQUIRE_REAL_ASSETS, "1")
        .status()
    {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!(
            "`workspace tests (real assets required)` failed with {status}"
        )),
        Err(err) => Err(format!(
            "`workspace tests (real assets required)` could not be started: {err}"
        )),
    }
}

fn cargo_tree_output(args: &[&str]) -> Result<String, String> {
    let cargo = cargo_program();
    println!(
        "[xtask verify] forbidden runtime dependency check: {} {}",
        cargo.to_string_lossy(),
        args.join(" ")
    );
    let output = Command::new(&cargo)
        .args(args)
        .output()
        .map_err(|err| format!("`cargo tree` could not be started: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "`cargo tree` failed with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn run_tree_ban_check() -> Result<(), String> {
    // Full transitive graph: ban every listed crate at any depth, except
    // the two documented `zbus`-internal transitives (see
    // `TRANSITIVE_ALLOWED_VIA_ZBUS`).
    let full_args = ["tree", "-p", "momoji", "-e", "normal", "--prefix", "none"];
    let full_output = cargo_tree_output(&full_args)?;
    let transitive_banned: Vec<&str> = BANNED_TREE_CRATES
        .iter()
        .copied()
        .filter(|name| !TRANSITIVE_ALLOWED_VIA_ZBUS.contains(name))
        .collect();
    let banned = find_banned_tree_crates(&full_output, &transitive_banned);
    if !banned.is_empty() {
        return Err(format!(
            "forbidden crates present in `cargo tree -p momoji -e normal`: {}",
            banned.join(", ")
        ));
    }
    // Direct (`momoji`) dependencies: ban the full list, `serde` and
    // `tracing` included.
    let direct_args = [
        "tree", "-p", "momoji", "-e", "normal", "--depth", "1", "--prefix", "none",
    ];
    let direct_output = cargo_tree_output(&direct_args)?;
    let banned = find_banned_tree_crates(&direct_output, &BANNED_TREE_CRATES);
    if banned.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "forbidden direct dependencies of `momoji`: {}",
            banned.join(", ")
        ))
    }
}

/// Report banned crates found in `cargo tree --prefix none` output.
/// Each line starts with the crate name (`name version ...`), so comparing
/// the first whitespace-delimited field matches crate names at a boundary
/// and never substring-matches (for example `tokio-util` is not `tokio`).
fn find_banned_tree_crates(output: &str, banned: &[&str]) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for line in output.lines() {
        let Some(first) = line.split_whitespace().next() else {
            continue;
        };
        if banned.contains(&first) && !found.iter().any(|name| name == first) {
            found.push(first.to_string());
        }
    }
    found
}

fn run_steps(mode: VerifyMode) -> Result<(), String> {
    run_step("formatting check", &["fmt", "--all", "--", "--check"])?;
    // Clippy warnings are promoted to errors (`-D warnings`): the
    // workspace must stay at zero warnings on every Linux host.
    run_step(
        "clippy",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    // Cross-target Clippy for `momoji` on both Linux targets. Clippy is
    // check-like, so no target linker is invoked. The current host
    // target is skipped to avoid duplicating the host pass above.
    for target in cross_clippy_targets_for_host(host_target_triple()) {
        run_step(
            &format!("clippy (momoji, {target})"),
            &[
                "clippy",
                "-p",
                "momoji",
                "--target",
                target,
                "--all-targets",
                "--",
                "-D",
                "warnings",
            ],
        )?;
    }
    run_step(
        "architecture and hygiene guards",
        &[
            "test",
            "-p",
            "momoji",
            "--test",
            "arch_deps",
            "--test",
            "repo_hygiene",
        ],
    )?;
    run_tree_ban_check()?;

    if mode.runs_host_tiers() {
        run_packer_tests()?;
        run_workspace_tests_with_real_assets()?;
        run_step("simulator (real assets)", &["xtask", "sim"])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{
        coverage_report, cross_clippy_targets_for_host, find_banned_tree_crates, parse_mode,
        VerifyMode, BANNED_TREE_CRATES,
    };

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn mode_parsing_defaults_to_fast_and_rejects_conflicts() {
        assert_eq!(parse_mode(&[]), Ok(VerifyMode::Fast));
        assert_eq!(parse_mode(&args(&["--fast"])), Ok(VerifyMode::Fast));
        assert_eq!(parse_mode(&args(&["--host"])), Ok(VerifyMode::Host));
        assert_eq!(parse_mode(&args(&["--ci"])), Ok(VerifyMode::Ci));
        assert_eq!(
            parse_mode(&args(&["--fast", "--host"])),
            Ok(VerifyMode::Host)
        );
        assert!(parse_mode(&args(&["--host", "--ci"])).is_err());
        assert!(parse_mode(&args(&["--bogus"])).is_err());
    }

    #[test]
    fn host_tiers_run_only_for_host_and_ci_modes() {
        assert!(!VerifyMode::Fast.runs_host_tiers());
        assert!(VerifyMode::Host.runs_host_tiers());
        assert!(VerifyMode::Ci.runs_host_tiers());
    }

    #[test]
    fn coverage_report_distinguishes_fast_from_full_verification() {
        let fast = coverage_report(VerifyMode::Fast);
        assert!(fast.contains("general-workspace-tests = NOT_RUN"), "{fast}");
        assert!(fast.contains("real-assets = NOT_CHECKED"), "{fast}");
        assert!(fast.contains("packer-tests = NOT_RUN"), "{fast}");
        assert!(fast.contains("simulator = NOT_RUN"), "{fast}");

        for mode in [VerifyMode::Host, VerifyMode::Ci] {
            let full = coverage_report(mode);
            assert!(full.contains("general-workspace-tests = PASS"), "{full}");
            assert!(full.contains("real-assets = PASS"), "{full}");
            assert!(full.contains("packer-tests = PASS"), "{full}");
            assert!(full.contains("simulator = PASS"), "{full}");
            assert!(!full.contains("NOT_RUN"), "{full}");
            assert!(!full.contains("NOT_CHECKED"), "{full}");
        }
    }

    #[test]
    fn cross_clippy_targets_skip_only_the_current_host() {
        // Unmatched Linux host (e.g. ARM64): neither target is the host, so both run.
        assert_eq!(
            cross_clippy_targets_for_host("aarch64-unknown-linux-gnu"),
            vec!["x86_64-unknown-linux-gnu", "armv7-unknown-linux-musleabihf"]
        );
        // Linux x86_64 host (GitHub CI): only ARMv7 is added.
        assert_eq!(
            cross_clippy_targets_for_host("x86_64-unknown-linux-gnu"),
            vec!["armv7-unknown-linux-musleabihf"]
        );
        // Linux ARMv7 host: only x86_64 Linux is added.
        assert_eq!(
            cross_clippy_targets_for_host("armv7-unknown-linux-musleabihf"),
            vec!["x86_64-unknown-linux-gnu"]
        );
        // Unknown / unmatched hosts conservatively run both.
        assert_eq!(cross_clippy_targets_for_host("").len(), 2);
    }

    #[test]
    fn tree_ban_check_matches_crate_names_at_boundaries() {
        let output = "\
momoji v0.7.0 (/workspace/momoji)\n\
libc v0.2.0\n\
tokio-util v0.7.0\n\
serde_json v1.0.0\n\
tokio v1.0.0\n\
serde v1.0.0\n\
tokio v1.0.0\n\
rusqlite v0.31.0\n";
        assert_eq!(
            find_banned_tree_crates(output, &BANNED_TREE_CRATES),
            vec![
                "tokio".to_string(),
                "serde".to_string(),
                "rusqlite".to_string()
            ]
        );
        let clean = "momoji v0.7.0\nzbus v5.0.0\nasync-io v2.0.0\n";
        assert!(find_banned_tree_crates(clean, &BANNED_TREE_CRATES).is_empty());
        assert!(find_banned_tree_crates("", &BANNED_TREE_CRATES).is_empty());
    }
}
