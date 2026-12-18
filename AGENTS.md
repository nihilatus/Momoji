# AGENTS.md — Momoji AI Development Guardrails & Architecture Rules

> [HARDWARE] [`docs/hardware/kobo-clara-bw.md`](docs/hardware/kobo-clara-bw.md) is the single source of truth (SSOT) for empirical hardware and OS behavior (Kobo Clara BW, firmware 4.46, Linux 4.9.77 ARMv7). **You MUST read it before** modifying Bluetooth, `evdev` input, frontlight, battery, suspend/resume, `fbdev`/`hwtcon` display, or storage logic. Never override hardware facts with desktop Linux or standard BlueZ assumptions, and always follow the relevant submodule `AGENTS.md` listed in §2.

## 0. How to Read This File — Tag Legend

Key guardrail bullets (the verify gate in §1 and all bullets in §3–§4) carry one tag so their severity and change authority are unambiguous:

- `[HARDWARE]` — Empirically measured physical/OS facts (source: [`docs/hardware/kobo-clara-bw.md`](docs/hardware/kobo-clara-bw.md)). Never relax without a new on-device measurement.
- `[POLICY]` — Maintainer-decided product/quality rules. Agents must not change these on their own; propose the change instead.
- `[DEFAULT]` — AI-chosen starting values (timings, thresholds, profile choices). Tunable by any later agent with the reason recorded in the commit message; never cite a `[DEFAULT]` as a hard spec to block relaxation.

---

## 1. Build, Test, Lint & Diagnostic Commands

- **Default AI Verification Policy (Local Windows 11 / Cloud Linux)**: **Use `cargo xtask verify` as the single local/AI verification entry point.** Do not download font/dictionary assets, compile the Mozc dictionary, or cross-compile ARMv7 locally unless explicitly requested:
  - [POLICY] Fast static gate (default, equivalent to `--fast`): `cargo xtask verify` — runs `cargo fmt --all -- --check` (run `cargo fmt --all` after edits), `cargo clippy --workspace --all-targets -- -D warnings` (zero-warning hard gate; Clippy is check-like, so no separate `cargo check` step) plus cross-target `cargo clippy -p momoji --target <target> --all-targets -- -D warnings` for `x86_64-unknown-linux-gnu` and `armv7-unknown-linux-musleabihf` (skipping whichever is the current host), `cargo test -p momoji --test arch_deps --test repo_hygiene`, and a forbidden-runtime-crate check on `cargo tree -p momoji -e normal`.
  - Full host check: `cargo xtask verify --host` — the `--fast` gate plus `cargo test --workspace` and `cargo xtask sim --allow-empty-assets --no-png`.
  - Real-asset CI gate: `cargo xtask verify --ci` — the `--fast` gate plus `cargo test --workspace` with `MOMOJI_REQUIRE_REAL_ASSETS=1` set on the child process and `cargo xtask sim --no-png`.
  - **Shell compatibility**: Local dev runs on Windows 11 PowerShell while cloud/CI runs on Linux Bash. Prefer cross-platform `cargo` / `cargo xtask` commands; never assume Bash-only inline env syntax (`VAR=1 cmd`), `export`, or `rm -rf` works on PowerShell—explicitly label shell-specific commands when needed.
  - **Windows `cargo check` blind spot**: Running `cargo check` on a Windows host skips type- and borrow-checking for `#[cfg(target_os = "linux")]` / `#[cfg(unix)]` code (and skips parsing conditionally gated module files). That static type/Clippy blind spot is now covered by the cross-target Clippy runs in `cargo xtask verify`; Linux cloud/GitHub CI remains the final authority for running Linux-only tests and real-asset tests.
  - [POLICY] **Scope & `#[allow]` Discipline**: When warnings or issues fall outside the current task scope, report them by default and do not modify unrelated code. Blanket allows are forbidden (`#![allow(...)]`, `allow(warnings)`, `allow(clippy::all)`, enforced by `repo_hygiene.rs`); any pinpoint `#[allow(...)]` must carry a one-line reason comment.
- **GitHub CI Full Verification & Release Gate** ([`.github/workflows/build-kobo.yml`](.github/workflows/build-kobo.yml)): Full format checks, real-asset tests, and ARMv7 static packaging are enforced by GitHub CI:
  - `test-host` keeps an early `cargo fmt --all -- --check` quick-fail before cache restore, builds or restores cached assets (`target/momoji-assets`, `target/asset-cache`), then runs the single gate `cargo xtask verify --ci`; `build-kobo-armv7` restores the same asset cache and builds the ARMv7 release bundle.
  - When `MOMOJI_REQUIRE_REAL_ASSETS=1` is set, `ime::tests::real_mozc_mmap_integration`, `render::font::tests::real_swash_font_variable_weight_integration`, `ui::writer_view::tests::vertical_rl_preserves_nfd_kana_dakuten_and_ivs_clusters`, and `ui::tests::ui_symbols_and_rendered_screens_are_covered_by_gothic_font` will **`panic!` immediately** if any of `momoji_mozc.bin`, `momoji_conn.bin`, `NotoSerifJP-VF.ttf`, or `NotoSansJP-VF.ttf` is missing. Without this env var, local `cargo test --workspace` gracefully skips missing-asset tests (see [`momoji/src/ime/AGENTS.md`](momoji/src/ime/AGENTS.md)).
  - Warning: Running `cargo run -p momoji` (non-test) on desktop Linux opens the real `/dev/fb0` (see [`momoji/src/display/AGENTS.md`](momoji/src/display/AGENTS.md)).
- **Reference Commands (Local Reproduction / CI Internal, Bash Syntax)**:
  - Build font & Mozc dictionary assets (requires network + `curl`; default output `target/momoji-assets`, cache `target/asset-cache`; built/cached by CI `test-host` and shared with `build-kobo-armv7`):
    ```bash
    cargo run --release -p xtask -- prepare-assets                                     # Build real assets (local repro / CI test-host)
    cargo run --release -p xtask -- prepare-assets --out-dir dist/.adds/momoji/assets  # Output directly to release bundle dir
    cargo run -p xtask -- prepare-fonts [--out-dir <dir>]
    cargo run -p xtask -- compile-mozc  [--out-dir <dir>] [--cache-dir <dir>]
    ```
  - Real-asset unit tests & headless scenario simulator (outputs PNG, `*.dirty.png`, and offline HTML gallery to `target/sim-output` by default):
    ```bash
    MOMOJI_REQUIRE_REAL_ASSETS=1 cargo test --workspace  # CI gate: panic! if real assets are missing
    cargo xtask sim                                      # Requires built target/momoji-assets (CI uses --no-png)
    cargo xtask sim --list                               # List built-in scenarios
    cargo xtask sim --scenario 02_ime                    # Run a single scenario
    cargo xtask sim --allow-empty-assets --no-png        # Optional: asset-free assertion regression (empty font + mini dict)
    ```
  - Kobo ARMv7 static cross-compilation (run by CI `build-kobo-armv7`; `armv7-unknown-linux-musleabihf`, zero external C display libraries, no `FBINK_DIR` needed; CI uses `ghcr.io/cross-rs/armv7-unknown-linux-musleabihf:main` and auto-detects `*musleabihf-gcc`, see [`.github/workflows/build-kobo.yml`](.github/workflows/build-kobo.yml)):
    ```bash
    CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=arm-linux-musleabihf-gcc \
      cargo build --release -p momoji --target armv7-unknown-linux-musleabihf
    ```
  - On-device diagnostics & helper scripts: read-only hardware probe (does not kill Nickel or enter the main loop) `/mnt/onboard/.adds/momoji/momoji --probe-hw`; generate external LLM context bundle via `python3 pack_for_llm.py` (outputs to `target/llm-context-*.md`).

---

## 2. Submodule Guidelines Index

Before editing any area below, you **MUST** read its corresponding submodule `AGENTS.md` (single-file hardware and FAT32 guardrails are in §3 and `docs/hardware/kobo-clara-bw.md`):

- `momoji/src/display/` -> [`display/AGENTS.md`](momoji/src/display/AGENTS.md) (`/dev/fb0` and MTK `hwtcon` display layer)
- `momoji/src/input/` -> [`input/AGENTS.md`](momoji/src/input/AGENTS.md) (`evdev`, `uhid`, and input device probing)
- `momoji/src/bluetooth/` -> [`bluetooth/AGENTS.md`](momoji/src/bluetooth/AGENTS.md) (D-Bus, `mtk` Bluedroid, and pairing agent)
- `momoji/src/ime/` and `xtask/` dictionary builder -> [`ime/AGENTS.md`](momoji/src/ime/AGENTS.md) (`mmap` dictionary format and POS ID `1851`/`1921` cross-module contract)

---

## 3. Global Toolchain, Architecture & Storage Guardrails

- [POLICY] **100% Pure-Rust Static Linking**: Rust Stable, Edition 2021. Runtime dependencies of `momoji` are strictly limited to `libc`, `swash`, `unicode-segmentation`, and `zbus` (must keep `default-features = false, features = ["async-io", "blocking-api"]`; never enable default features that pull in `tokio`). **Strictly forbid adding C/`.so` dependencies** (e.g., `libdbus-sys`, `freetype-sys`, `openssl-sys`, `rusqlite`) as well as `serde`/`clap`/`anyhow`/`tracing`. Keep config and TSV parsers hand-written; emit diagnostics via `eprintln!("[module-tag] ...")` (`println!` is reserved exclusively for `--probe-hw` reports).
- [POLICY] **Module Layering Red Line**: Do not introduce upward `crate::` dependencies from lower modules to `app`, `ui`, or `bluetooth`. The authoritative edge list is solely `dep_rule()` (its allowlist) in [`momoji/tests/arch_deps.rs`](momoji/tests/arch_deps.rs) — do not hand-copy or duplicate the rules here; change them only there. It is enforced by `cargo test -p momoji --test arch_deps` including `#[cfg(test)]` code, self-referential `momoji::<module>` spellings, and `super::<module>` in first-layer module files. Static guardrails in [`momoji/tests/repo_hygiene.rs`](momoji/tests/repo_hygiene.rs) (direct-dependency allowlist and `zbus` features, file hygiene, toolchain alignment, Markdown links, `// SAFETY:` comments, `println!` scope, the `/var/log`/`/var/lib` ban, and the blanket `allow` ban) run through `cargo xtask verify`.
- [HARDWARE] **32-bit ARMv7 vs. 64-bit Host**: Target hardware is 32-bit ARMv7 (`usize`/`libc::c_ulong` = **4 bytes**, no swap, ~304 MiB usable RAM); `libc::c_char` is `i8` on `x86_64` Linux and `u8` on ARMv7 Linux (never drop `as u8` casts based on a single target). Any change to `#[repr(C)]` kernel UAPI structs must preserve 32/64-bit `size_of`/`offset_of!` assertions. All `mmap` lengths, `u64` file sizes, and offset arithmetic must use `usize::try_from` (checking `isize::MAX`) and `checked_add`/`checked_mul`. System-level FFI (`display/fbdev/`, `ime/mozc_dict.rs`, `input/evdev/`) must use `OwnedFd`/`BorrowedFd`/`AsFd`, `NonNull`, and a `// SAFETY:` comment on every `unsafe` block.
- [POLICY] **Cross-Platform Host Hygiene (Windows 11 Local / Linux Cloud & CI)**:
  - **Line Endings**: Always use Unix `LF` (`\n`), enforced by `.gitattributes` (critical for Kobo `.sh` scripts and text/JSONL test fixtures). Never introduce `CRLF` unless explicitly editing `.bat`/`.cmd`/`.ps1` files.
  - **Windows-Safe Repo & Test Paths**: Never commit or generate filenames containing Windows-forbidden characters (`<>:"/\|?*`), trailing dots/spaces, Windows reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`-`COM9`, `LPT1`-`LPT9`, with or without extensions), case-only collisions in the same directory, or Git symlinks.
  - **Host vs. Target Path Scope**: Target Kobo runtime code intentionally uses POSIX paths (`/dev/fb0`, `/tmp/momoji.log`, `/mnt/onboard/.adds/momoji/`). In **host-side tools (`xtask`), tests, and fixtures**, always build paths with `std::path::Path`/`PathBuf` and `std::env::temp_dir()` instead of hardcoding `/tmp` or OS-specific separators, and properly gate Linux-only syscalls/tests (`#[cfg(target_os = "linux")]`) so Windows `cargo check --workspace --all-targets` and host tests stay green.
- [POLICY] **Grapheme Cluster Boundary Rule**: All cursor movement, selection, Backspace/Delete, and character/`genkoyoshi` grid counting must go through `unicode-segmentation` (`writer/cjk_rules.rs`). Never slice with `.chars()` or raw byte offsets (which corrupt combining dakuten kana, IVS variation selectors, and ZWJ emoji).
- [HARDWARE] **Storage & FAT32 Atomic Writes**: Never write to `/var/log` or `/var/lib` (16 KB tmpfs). Place transient data and live logs in `/tmp` (`/tmp/momoji.log` is auto-truncated before suspend); place persistent data under `/mnt/onboard/.adds/momoji/` (`vfat` has no POSIX `+x`; `.sh` scripts must use Unix `LF` and be launched via `/bin/sh`). Atomic write helpers (`sync_dir` ignoring `InvalidInput`/`Unsupported`, `write_atomic_with`, `write_atomic_bytes`, `append_path_suffix`) and boolean parsers (`parse_bool_str`, `env_bool`, `env_flag_enabled`) live centrally in `sys_util.rs`. The sole two-phase `.tmp.save` -> `.bak` -> `.tmp` -> target recovery flow is `writer/drafts/mod.rs::write_snapshot_to_disk`, sharing `sync_dir` (see [`kobo-clara-bw.md` §1, §6](docs/hardware/kobo-clara-bw.md)).
- [HARDWARE] **Single-File Hardware Guardrails (`hardware.rs`) & Explicit Non-Goals**: LM3630A dual-channel frontlight must strictly enforce **`leda <= 251`, `ledb <= 254`, and relative total current `<= 1.08` (never write `255` to both channels simultaneously)**; ignore the invalid `mxc_msp430.0` and nonexistent `color` sysfs nodes. **Read [`kobo-clara-bw.md` §4](docs/hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) first** for the full blending curve, 4-scenario write ordering, and wake retry logic. USB OTG Host is hardware-unsupported (see [§5](docs/hardware/kobo-clara-bw.md#5-usb-otg--wired-keyboard--explicitly-unsupported-non-goal)); never implement wired USB keyboards or software Host-mode switching.

---

## 4. Runtime Loop & System Handoff Invariants

- [DEFAULT] **80ms Event Coalescing & Non-Blocking Main Thread**: Keep slow I/O (D-Bus, `evdev`) on background threads communicating over `mpsc`. The main loop waits at most 80ms for the first event, drains all queued events via `try_recv()`, and merges them with `RefreshMode::merge` (`ForceFull > QualityGc16 > FastDu > None`) into a single `render_and_flush`.
- [POLICY] **Logical Canvas / Native Coordinate Symmetry**: Perform all layout, rendering, and hit-testing in rotated logical coordinates. Convert only at hardware boundaries via `GrayCanvas::project_to_native` and `native_touch_to_logical` (`1072x1448`), which must remain strict mathematical inverses.
- [DEFAULT] **30-Second Shared Silent Flush & Suspend Data-Loss Guard**: Drafts, settings, and learned word frequency share `dirty_since` and batch-flush after 30 seconds via `flush_all_dirty` (reverting to saved content clears the dirty flag and skips disk writes); when learned entries exceed 2,000, background learning flushes stretch to 5 minutes (forced flushes unchanged). **If flushing drafts fails before suspend, abort suspend and remain in the foreground to warn the user.**
- [POLICY] **Nickel Foreground Takeover & Exit-Code Protocol**: `start_momoji.sh` fully terminates Nickel on launch (never `SIGSTOP`); the Rust binary must never attempt to resume Nickel. Exit code `0` = reboot back to Kobo; `42` = low battery (`<= 15%` and not charging) save-and-poweroff. When `MOMOJI_MANAGED_LAUNCHER=1` is set, Rust only calls `std::process::exit(code)`, delegating `/tmp/momoji.log` tail persistence, `sync`, and `reboot`/`poweroff` to the launcher script's `EXIT` trap.
