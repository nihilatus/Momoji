# AGENTS.md — Momoji AI Development Guardrails & Architecture Rules

> [HARDWARE] [`docs/hardware/kobo-clara-bw.md`](docs/hardware/kobo-clara-bw.md) is the single source of truth (SSOT) for empirical hardware and OS behavior (Kobo Clara BW, firmware 4.46, Linux 4.9.77 ARMv7). **You MUST read it before** modifying Bluetooth, `evdev` input, frontlight, battery, suspend/resume, `fbdev`/`hwtcon` display, or storage logic. Never override hardware facts with desktop Linux or standard BlueZ assumptions, and always follow the relevant submodule `AGENTS.md` listed in §2.

## 0. How to Read This File — Tag Legend

Key guardrail bullets (the policy rules in §1 and all bullets in §3–§4) carry one tag so their severity and change authority are unambiguous:

- `[HARDWARE]` — Empirically measured physical/OS facts (source: [`docs/hardware/kobo-clara-bw.md`](docs/hardware/kobo-clara-bw.md)). Never relax without a new on-device measurement.
- `[POLICY]` — Maintainer-decided product/quality rules. Agents must not change these on their own; propose the change instead.
- `[DEFAULT]` — AI-chosen starting values (timings, thresholds, profile choices). Tunable by any later agent with the reason recorded in the commit message; never cite a `[DEFAULT]` as a hard spec to block relaxation.

---

## 1. Build, Test, Lint & Diagnostic Commands

- [POLICY] **Use `cargo xtask verify` as the single local/AI verification entry point**; do not download font/dictionary assets, compile the Mozc dictionary, or cross-compile ARMv7 locally unless explicitly requested or required to prepare assets for `--host`/`--ci`. Tiers: `--fast` (default pre-commit/inner loop, touches no assets), `--host` before handoff and `--ci` in GitHub CI (both require real assets prepared beforehand; step details in the `xtask/src/verify.rs` header; full commands and CI gate details in [`docs/developer-map.md`](docs/developer-map.md#5-建置與驗證指令)). A default/`--fast` pass must be reported only as fast-check coverage: apart from the `arch_deps`/`repo_hygiene` guard tests, it does not run the general workspace suite, packer tests, or simulator unless `--host`/`--ci` also ran. All hosts are Linux (WSL2/CI); non-Linux is rejected by the `compile_error!` guard in `momoji/src/lib.rs`.
- [POLICY] **Scope & `#[allow]` Discipline**: When warnings or issues fall outside the current task scope, report them by default and do not modify unrelated code. Blanket allows are forbidden (`#![allow(...)]`, `allow(warnings)`, `allow(clippy::all)`, enforced by `repo_hygiene.rs`); any pinpoint `#[allow(...)]` must carry a one-line reason comment.
- Warning: Running `cargo run -p momoji` (non-test) on desktop Linux opens the real `/dev/fb0` (see [`momoji/src/display/AGENTS.md`](momoji/src/display/AGENTS.md)). Diagnostics: on-device `--probe-hw` (read-only, does not kill Nickel); LLM context bundle via `python3 pack_for_llm.py`.

---

## 2. Submodule Guidelines Index

Before editing any area below, you **MUST** read its corresponding submodule `AGENTS.md` (single-file hardware and FAT32 guardrails are in §3 and `docs/hardware/kobo-clara-bw.md`):

- `momoji/src/display/` -> [`display/AGENTS.md`](momoji/src/display/AGENTS.md) (`/dev/fb0` and MTK `hwtcon` display layer)
- `momoji/src/input/` -> [`input/AGENTS.md`](momoji/src/input/AGENTS.md) (`evdev`, `uhid`, and input device probing)
- `momoji/src/bluetooth/` -> [`bluetooth/AGENTS.md`](momoji/src/bluetooth/AGENTS.md) (D-Bus, `mtk` Bluedroid, and pairing agent)
- `momoji/src/ime/` and `xtask/` dictionary builder -> [`ime/AGENTS.md`](momoji/src/ime/AGENTS.md) (`mmap` dictionary format and POS ID `1851`/`1921` cross-module contract)
- Newcomer/AI entry point -> [`docs/developer-map.md`](docs/developer-map.md) (module responsibilities, five end-to-end call paths, where to start for a change, SSOT index; index only — not an SSOT itself)
- Map sync rule: update the map in the same change for any L1+ change (full trigger list in its maintenance rules)

---

## 3. Global Toolchain, Architecture & Storage Guardrails

- [POLICY] **100% Pure-Rust Static Linking**: Rust Stable, Edition 2021. Runtime dependencies of `momoji` are strictly limited to `libc`, `swash`, `unicode-segmentation`, and `zbus` (must keep `default-features = false, features = ["async-io", "blocking-api"]`; never enable default features that pull in `tokio`). **Strictly forbid adding C/`.so` dependencies** (e.g., `libdbus-sys`, `freetype-sys`, `openssl-sys`, `rusqlite`) as well as `serde`/`clap`/`anyhow`/`tracing`. Keep config and TSV parsers hand-written; emit diagnostics via `eprintln!("[module-tag] ...")` (`println!` is reserved exclusively for `--probe-hw` reports).
- [POLICY] **Module Layering Red Line**: Do not introduce upward `crate::` dependencies from lower modules to `app`, `ui`, or `bluetooth`. The authoritative edge list is solely `dep_rule()` (its allowlist) in [`momoji/tests/arch_deps.rs`](momoji/tests/arch_deps.rs) — do not hand-copy or duplicate the rules here; change them only there. Enforcement details (including `#[cfg(test)]` code and alternate spellings) are in that file's header and in [`momoji/tests/repo_hygiene.rs`](momoji/tests/repo_hygiene.rs); both run through `cargo xtask verify`.
- [HARDWARE] **32-bit ARMv7 vs. 64-bit Host**: Target hardware is 32-bit ARMv7 (`usize`/`libc::c_ulong` = **4 bytes**, no swap, ~304 MiB usable RAM); `libc::c_char` is `i8` on `x86_64` Linux and `u8` on ARMv7 Linux (never drop `as u8` casts based on a single target). Any change to `#[repr(C)]` kernel UAPI structs must preserve 32/64-bit `size_of`/`offset_of!` assertions. All `mmap` lengths, `u64` file sizes, and offset arithmetic must use `usize::try_from` (checking `isize::MAX`) and `checked_add`/`checked_mul`. System-level FFI (`display/fbdev/`, `ime/mozc_dict.rs`, `input/evdev/`) must use `OwnedFd`/`BorrowedFd`/`AsFd`, `NonNull`, and a `// SAFETY:` comment on every `unsafe` block.
- [POLICY] **Host vs. Target Path Scope**: Target Kobo runtime code intentionally uses POSIX paths (`/dev/fb0`, `/tmp/momoji.log`, `/mnt/onboard/.adds/momoji/`). In **host-side tools (`xtask`), tests, and fixtures**, always build paths with `std::path::Path`/`PathBuf` and `std::env::temp_dir()` instead of hardcoding OS-specific separators; do not add non-Linux fallback modules or platform-conditional shims.
- [POLICY] **Grapheme Cluster Boundary Rule**: All cursor movement, selection, Backspace/Delete, and character/`genkoyoshi` grid counting must go through `unicode-segmentation` (`writer/cjk_rules.rs`). Never slice with `.chars()` or raw byte offsets (which corrupt combining dakuten kana, IVS variation selectors, and ZWJ emoji).
- [HARDWARE] **Storage & FAT32 Atomic Writes**: Never write to `/var/log` or `/var/lib` (16 KB tmpfs). Place transient data and live logs in `/tmp` (`/tmp/momoji.log` is auto-truncated before suspend); place persistent data under `/mnt/onboard/.adds/momoji/` (`vfat` has no POSIX `+x`; `.sh` scripts must use Unix `LF` and be launched via `/bin/sh`). Atomic write helpers (`sync_dir` ignoring `InvalidInput`/`Unsupported`, `write_atomic_with`, `write_atomic_bytes`, `append_path_suffix`) and boolean parsers (`parse_bool_str`, `env_bool`, `env_flag_enabled`) live centrally in `sys_util.rs`. The sole two-phase `.tmp.save` -> `.bak` -> `.tmp` -> target recovery flow is `writer/drafts/mod.rs::write_snapshot_to_disk`, sharing `sync_dir` (see [`kobo-clara-bw.md` §1, §6](docs/hardware/kobo-clara-bw.md)).
- [HARDWARE] **Single-File Hardware Guardrails (`hardware.rs`) & Explicit Non-Goals**: LM3630A dual-channel frontlight must strictly enforce **`leda <= 251`, `ledb <= 254`, and relative total current `<= 1.08` (never write `255` to both channels simultaneously)**; ignore the invalid `mxc_msp430.0` and nonexistent `color` sysfs nodes. **Read [`kobo-clara-bw.md` §4](docs/hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) first** for the full blending curve, 4-scenario write ordering, and wake retry logic. USB OTG Host is hardware-unsupported (see [§5](docs/hardware/kobo-clara-bw.md#5-usb-otg--wired-keyboard--explicitly-unsupported-non-goal)); never implement wired USB keyboards or software Host-mode switching.

---

## 4. Runtime Loop & System Handoff Invariants

- [DEFAULT] **80ms Event Coalescing & Non-Blocking Main Thread**: Keep slow I/O (D-Bus, `evdev`) on background threads communicating over `mpsc`. The main loop waits at most 80ms for the first event, drains all queued events via `try_recv()`, and merges them with `RefreshMode::merge` (`ForceFull > QualityGc16 > FastDu > None`) into a single `render_and_flush`.
- [POLICY] **Logical Canvas / Native Coordinate Symmetry**: Perform all layout, rendering, and hit-testing in rotated logical coordinates. Convert only at hardware boundaries via `GrayCanvas::project_to_native` and `native_touch_to_logical` (`1072x1448`), which must remain strict mathematical inverses.
- [DEFAULT] **30-Second Shared Silent Flush & Suspend Data-Loss Guard**: Drafts, settings, and learned word frequency share `dirty_since` and batch-flush after 30 seconds via `flush_all_dirty` (reverting to saved content clears the dirty flag and skips disk writes); when learned entries exceed 2,000, background learning flushes stretch to 5 minutes (forced flushes unchanged). **If flushing drafts fails before suspend, abort suspend and remain in the foreground to warn the user.**
- [POLICY] **Nickel Foreground Takeover & Exit-Code Protocol**: `start_momoji.sh` fully terminates Nickel on launch (never `SIGSTOP`); the Rust binary must never attempt to resume Nickel, and must never call `reboot`/`poweroff` itself — it only reports its exit code. Exit code `0` = reboot back to Kobo; `42` = low battery (`<= 15%` and not charging) save-and-poweroff. The launcher script's `EXIT` trap owns `/tmp/momoji.log` tail persistence, final `sync`, and `reboot`/`poweroff`; `MOMOJI_MANAGED_LAUNCHER` currently also gates `/tmp/momoji.log` trimming before suspend.
