# AGENTS.md — Momoji AI Development Guardrails

> Pure-Rust Japanese writer deck running natively on **Kobo Clara BW N365** (fw 4.46, Linux 4.9.77, 32-bit ARMv7, 438 MiB RAM (~355 MiB free), no swap). Hardware/OS facts live only in [`docs/hardware/kobo-clara-bw.md`](docs/hardware/kobo-clara-bw.md) (SSOT); never override them with desktop Linux or standard BlueZ assumptions. Module index: [`docs/developer-map.md`](docs/developer-map.md).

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
| `momoji/src/lexicon/` | [lexicon/AGENTS.md](momoji/src/lexicon/AGENTS.md) |
| `momoji/src/writer/` | [writer/AGENTS.md](momoji/src/writer/AGENTS.md) |
| `momoji/src/app/` | [app/AGENTS.md](momoji/src/app/AGENTS.md) |
| `momoji/src/hardware/` | [SSOT §4](docs/hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) |
| `momoji/src/runtime/` | [runtime/AGENTS.md](momoji/src/runtime/AGENTS.md) |
| storage, launchers, NickelMenu | SSOT §1, §6 |
| environment variables | [docs/environment.md](docs/environment.md) |
| verification tiers | [`xtask/src/verify.rs`](xtask/src/verify.rs) header (SSOT) |
| product scope, Non-Goals, architecture | [docs/decisions.md](docs/decisions.md) |

Structural changes (modules, call paths, task entry points, SSOT paths) update `docs/developer-map.md` in the same change (24 KiB budget; no per-symbol catalogs or refactor history).

## 2. Verify & Report

- [POLICY] Entry point: `cargo xtask verify` (`--fast` for mid-edit loops only; never counts as finished).
- [POLICY] **Final test / handoff / "done" (including cloud AI): `cargo run --release -p xtask -- prepare-assets` (network download authorized), then `cargo xtask verify --host`.** (`--ci` is GitHub Actions only; skip ARMv7 cross-compiling unless asked.)
- [POLICY] Report the exact tier run. Runs with `MOMOJI_REQUIRE_REAL_ASSETS=0` are partial. If `--host` could not run, state why and do not call the work verified. Check gitignored `target/momoji-assets/` before claiming real assets are missing.
- [POLICY] Report out-of-scope warnings/issues instead of editing unrelated code. Every pinpoint `#[allow(...)]` needs a one-line reason comment.
- Never `cargo run -p momoji` on desktop (opens real `/dev/fb0`); use `cargo xtask sim`.

## 3. Global Invariants (not fully test-enforced — read these)

- [HARDWARE] **32-bit ABI**: `usize`/`c_ulong` = 4 bytes; `libc::c_char` is `u8` on ARMv7, `i8` on x86_64 (keep `as u8` casts). Check `mmap`/file lengths and offsets with `usize::try_from` (`<= isize::MAX`) and `checked_add`/`checked_mul`. Keep 32/64-bit `size_of`/`offset_of!` asserts on `#[repr(C)]` UAPI structs. FFI uses `OwnedFd`/`BorrowedFd`/`AsFd`/`NonNull`.
- [HARDWARE] **Frontlight (LM3630A)**: **`leda <= 251`, `ledb <= 254`, combined relative current `<= 1.08`; never write `255` to both channels.** (SSOT §4.)
- [HARDWARE] **MTK Bluedroid**: Kobo runs MTK Bluedroid over system D-Bus, not standard BlueZ; obey `bluetooth/AGENTS.md` and SSOT §2.
- [HARDWARE] **Storage & FAT32**: Transient data and live logs in `/tmp`; persistent data under `/mnt/onboard/.adds/momoji/` (FAT32 has no directory `fsync`; SSOT §1), written through `sys_util` atomic helpers, WAL, or the sole draft writer (writer AGENTS §1).
- [POLICY] **Grapheme clusters**: Cursor movement, selection, Backspace/Delete, and counting go through `unicode-segmentation` (`writer/cjk_rules/`); never `.chars()` or raw byte offsets.
- [POLICY] **Coordinates**: Layout, rendering, and hit-testing use logical coordinates; convert only via strict inverses `GrayCanvas::project_to_native` / `native_touch_to_logical`.
- [DEFAULT] **Non-blocking main thread**: Slow I/O (D-Bus, `evdev`) runs on background threads over `mpsc`; main loop coalesces queued events into one `render_and_flush`.
- [POLICY] **Pre-suspend safety**: If flushing drafts fails before suspend, abort suspend and stay in the foreground to warn the user.
- [POLICY] **Config & parsers**: Runtime `AppConfig::load_file` may fall back only with a path-and-line diagnostic; simulator/test fixtures use `load_file_strict`. Unknown values map to explicit variants. Config and TSV parsers stay hand-written; diagnostics use `eprintln!("[module-tag] ...")`.
- [POLICY] **Paths**: Host tools/tests/fixtures use `Path`/`PathBuf`/`std::env::temp_dir()`; target runtime keeps POSIX paths. Linux-only: no platform shims.

## 4. System Handoff Contract

- [POLICY] Required assets (3 fonts, `momoji_mozc.bin`, `momoji_conn.bin`) pass read-only `--check-assets` preflight before Nickel, Wi-Fi, fbdev, or user data are touched; production never falls back to an empty dictionary or no fonts (SSOT §6).
- [POLICY] Launcher terminates Nickel (never `SIGSTOP`). Rust binary never resumes Nickel or calls `reboot`/`poweroff`; it exits `0` (reboot to Kobo) or `42` (low battery `<= 15%`, not charging). Launcher `EXIT` trap owns log persistence, final `sync`, and reboot/poweroff.

## 5. Test-Enforced Rules

Mechanically enforced by `cargo xtask verify` — see [`momoji/tests/arch_deps.rs`](momoji/tests/arch_deps.rs) (`dep_rule()` DAG), [`momoji/tests/repo_hygiene/`](momoji/tests/repo_hygiene/main.rs) (dependency/zbus allowlist, FAT32/LF hygiene, `/var/log` ban, direct-write allowlist, `ENV_VAR_REGISTRY`, blanket-allow ban, 750-line cap, `too_many_arguments = 0`, state-free layers, read-only `ui/`), and [`xtask/src/verify.rs`](xtask/src/verify.rs) (tree ban, fmt, host/ARMv7 Clippy `-D warnings`).

- [POLICY] **Never edit a guard test, its allowlist, or `dep_rule()` to make a change pass; if a rule blocks legitimate work, stop and propose the change.**

## 6. Maintaining This File

- Add a rule here only if it is cross-module **and** not test-enforced or silently easy to get wrong. One home per rule; everywhere else links here.
- Size budget: 8 KiB (`ROOT_AGENTS_MD_MAX_BYTES = 8192` in `momoji/tests/repo_hygiene/docs_scripts.rs`).
