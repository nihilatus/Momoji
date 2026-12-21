# AGENTS.md — Momoji AI Development Guardrails

> Momoji is a pure-Rust Japanese writer deck running natively on **Kobo Clara BW N365** (fw 4.46, Linux 4.9.77, 32-bit ARMv7, 438 MiB RAM (~355 MiB free), no swap). Hardware/OS facts live only in [`docs/hardware/kobo-clara-bw.md`](docs/hardware/kobo-clara-bw.md) (SSOT); never override them with desktop Linux or standard BlueZ assumptions. Module map and call paths: [`docs/developer-map.md`](docs/developer-map.md) (index, not an SSOT).

## 0. Tags

- `[HARDWARE]` — measured on device. Relax only with a new on-device measurement.
- `[POLICY]` — maintainer rule. Never change it on your own; propose the change instead.
- `[DEFAULT]` — AI-chosen value (timings, thresholds). Tunable; record the reason in the commit message.

## 1. Read Before You Edit

| Touching | Read first |
| :--- | :--- |
| `momoji/src/display/` | [display/AGENTS.md](momoji/src/display/AGENTS.md) + SSOT §4 |
| `momoji/src/input/` | [input/AGENTS.md](momoji/src/input/AGENTS.md) + SSOT §3, §5 |
| `momoji/src/bluetooth/` | [bluetooth/AGENTS.md](momoji/src/bluetooth/AGENTS.md) + SSOT §2 |
| `momoji/src/ime/`, `xtask` dictionary builder | [ime/AGENTS.md](momoji/src/ime/AGENTS.md) |
| `momoji/src/writer/` | [writer/AGENTS.md](momoji/src/writer/AGENTS.md) |
| `momoji/src/app/` | [app/AGENTS.md](momoji/src/app/AGENTS.md) |
| `momoji/src/hardware.rs` (frontlight, battery, suspend) | [SSOT §4](docs/hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) |
| storage paths, launcher scripts, NickelMenu | SSOT §1, §6 |
| environment variables | [docs/environment.md](docs/environment.md) |
| verification tiers | [`xtask/src/verify.rs`](xtask/src/verify.rs) header (SSOT) |

L1+ changes update `docs/developer-map.md` in the same change (see its maintenance rules).

## 2. Verify & Report

- [POLICY] Single entry point `cargo xtask verify`. Inner loop (mid-edit only): `--fast`, touches no assets; do not download assets there.
- [POLICY] **Final test / handoff / "done" (including cloud AI): run `cargo run --release -p xtask -- prepare-assets` (network download is authorized for this), then `cargo xtask verify --host`.** `--fast` alone never counts as finished. `--ci` is for GitHub Actions only; the cloud AI runs `--host`, the same real-assets gate. ARMv7 cross-compiling stays out unless asked.
- [POLICY] Report exactly which tier ran. A `--fast` pass is not the workspace test suite; runs with `MOMOJI_REQUIRE_REAL_ASSETS=0` are partial and must be reported as partial. If `--host` could not run, say so and why; do not call the work verified.
- Before reporting real assets as missing, check the gitignored default `target/momoji-assets/` (or run `cargo xtask verify --host`); do not infer absence from tracked files or a top-level `assets/` directory.
- [POLICY] Out-of-scope warnings or issues: report them, do not modify unrelated code. Every pinpoint `#[allow(...)]` carries a one-line reason comment.
- Do not `cargo run -p momoji` on a desktop host: it opens the real `/dev/fb0`. Use `cargo xtask sim`.

## 3. Global Invariants (not fully test-enforced — read these)

- [HARDWARE] 32-bit target: `usize`/`c_ulong` = 4 bytes; `libc::c_char` is `u8` on ARMv7, `i8` on x86_64 (keep `as u8` casts). `mmap` lengths, file sizes, offsets: `usize::try_from` (check `isize::MAX`) + `checked_add`/`checked_mul`. Keep 32/64-bit `size_of`/`offset_of!` asserts on `#[repr(C)]` UAPI structs. FFI uses `OwnedFd`/`BorrowedFd`/`AsFd`/`NonNull`.
- [HARDWARE] Frontlight (LM3630A): **`leda <= 251`, `ledb <= 254`, combined relative current `<= 1.08`; never write `255` to both channels.** Read SSOT §4 for the blending curve, write ordering, and wake retry before touching `hardware.rs`.
- [POLICY] Grapheme clusters: cursor movement, selection, Backspace/Delete, and character/grid counting go through `unicode-segmentation` (`writer/cjk_rules.rs`); never `.chars()` or raw byte offsets.
- [POLICY] Layout, rendering, and hit-testing happen in logical coordinates; convert only via `GrayCanvas::project_to_native` / `native_touch_to_logical`, which stay strict inverses.
- [DEFAULT] The main thread never blocks: slow I/O (D-Bus, `evdev`) runs on background threads over `mpsc`; the main loop coalesces queued events into one `render_and_flush` (developer-map §2.1, §2.3).
- [HARDWARE] Storage: transient data and live logs in `/tmp`; persistent data under `/mnt/onboard/.adds/momoji/` (FAT32 quirks: SSOT §1), written through `sys_util` atomic helpers or designated sole write paths (writer AGENTS §1).
- [POLICY] If flushing drafts fails before suspend, abort suspend and stay in the foreground to warn the user.
- [POLICY] Config: runtime `AppConfig::load_file` may fall back only with a path-and-line diagnostic; simulator/test fixtures use `load_file_strict`. Unknown values become explicit variants, never an arbitrary valid one.
- [POLICY] Diagnostics go through `eprintln!("[module-tag] ...")`; config and TSV parsers stay hand-written.
- [POLICY] Host tools/tests/fixtures build paths with `Path`/`PathBuf`/`std::env::temp_dir()`; target runtime keeps POSIX paths. Linux-only: no platform shims.

## 4. System Handoff Contract

- [POLICY] Required assets (3 fonts, `momoji_mozc.bin`, `momoji_conn.bin`) pass the read-only `--check-assets` preflight before Nickel, Wi-Fi, fbdev, or user data are touched; production never falls back to an empty dictionary or no fonts. Details: developer-map §2.6, SSOT §6.
- [POLICY] The launcher terminates Nickel (never `SIGSTOP`). The Rust binary never resumes Nickel and never calls `reboot`/`poweroff`; it only exits: `0` = reboot back to Kobo, `42` = low battery (`<= 15%`, not charging) save-and-poweroff. The launcher `EXIT` trap owns log persistence, final `sync`, and reboot/poweroff.
- [HARDWARE] USB OTG host and wired keyboards are a non-goal (SSOT §5).

## 5. Test-Enforced Rules

As binding as §2–§4; listed briefly only because `cargo xtask verify --fast` catches violations. Design around them up front. **[POLICY] Never edit a guard test, its allowlist, or `dep_rule()` to make a change pass; if a rule blocks legitimate work, stop and propose the change.**

| Rule | Enforced by (`momoji/tests/repo_hygiene.rs` unless noted) |
| :--- | :--- |
| `momoji` runtime deps are only `libc`, `swash`, `unicode-segmentation`, `zbus` (no default features, never `tokio`). No C/`.so` crates, `serde`, `clap`, `anyhow`, `tracing` | `momoji_direct_dependencies_match_allowlist_and_zbus_features`; `verify.rs` tree ban |
| No upward `crate::` dependencies from lower modules to `app`, `ui`, `bluetooth` | `arch_deps.rs` `dep_rule()` (sole edge list) |
| No blanket `#![allow(...)]`, `allow(warnings)`, `allow(clippy::all)` | `non_test_src_has_no_blanket_allow` |
| Never write to `/var/log` or `/var/lib` (16 KB tmpfs) | `src_strings_do_not_reference_var_log_or_var_lib` |
| Direct persistent writes in `momoji/src/` (`fs::write`/`File::create`/`OpenOptions`/`rename`/`sync_all`) only in allowlisted `sys_util`, WAL, sole-draft-write, recovery-adoption, and device-node paths | `runtime_src_direct_writes_stay_in_allowlisted_paths` |
| Env names go through `ENV_*`, `ENV_VAR_REGISTRY`, and `docs/environment.md` | `env_names_use_registry_and_are_documented` |
| NickelMenu/launcher chains run asset preflight before takeover | `kobo_launch_chains_gate_takeover_on_required_assets` |
| Every `unsafe` block has `// SAFETY:`; `println!` only in `--probe-hw` | Clippy `undocumented_unsafe_blocks`, `print_stdout` (deny) |
| Relative Markdown links and fragments resolve | `markdown_links_fragments_and_paths_resolve` |

## 6. Maintaining This File

- Add a rule here only if it is cross-module **and** not test-enforced or silently easy to get wrong. Otherwise use the module `AGENTS.md`, a doc comment at the point of use, or a test assertion message.
- One home per rule; everywhere else links to it, never copies it.
- Size budget: 8 KiB (8192 bytes), enforced by `repo_hygiene::root_agents_md_within_size_budget`.
