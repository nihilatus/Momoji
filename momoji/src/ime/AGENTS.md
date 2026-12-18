# AGENTS.md — `momoji/src/ime` Japanese IME Guidelines

> This module is a UI-free, hardware-independent offline Japanese IME core (US/JIS layouts, Romaji and fiction punctuation shortcuts, `mmap` Mozc dictionary, Lattice + Viterbi two-stage multi-clause conversion, homophone glosses, and TSV user/learning dictionaries).

## 1. Binary Asset Backward-Compatibility Contract (`KDMD` v1 / `KDCN`)

- The lightweight CI update package `momoji-update` **does not bundle fonts or binary Mozc dictionaries**.
- **Never modify** the magic headers or binary field layouts of `momoji_mozc.bin` (`KDMD` v1) and `momoji_conn.bin` (`KDCN`), or the Mozc POS IDs relied upon by the user dictionary (`1851` common noun, `1921` personal name; kept in sync across `xtask/src/main.rs` and `ime/user_dict.rs`).
- If a binary format change is unavoidable, **bump the format version and instruct users to re-download the full `momoji-release`**. Production startup must reject missing, unreadable, malformed, or version-incompatible assets in the pre-Nickel-takeover preflight and must never fall back to `EmptyKkcDictionary`; the NickelMenu failure message includes the full-package requirement and reminders to back up `drafts/`, `dict/user_dict.tsv`, and `dict/learned_freq.tsv`. `EmptyKkcDictionary` remains available only to tests and explicitly asset-free host tooling, not the Kobo production startup path.

## 2. Single Source of Truth for `ImePrefs` (No Duplicate Caches)

- `japanese_mode`, `keyboard_layout`, `space_width_mode`, and `vertical_arrow_mode` are defined centrally in `ime::ImePrefs` and owned solely by `AppConfig.ime`.
- `JapaneseImeController` remains stateless with respect to preferences, reading and writing toggles exclusively via `handle_key(..., &mut ImePrefs, ...)`.
- Route all preference changes through `WriterApp::update_config` to maintain dirty tracking (flush uncommitted preedit text before switching back to alphanumeric mode from the menu). **Never cache preference fields redundantly in the controller or UI.**

## 3. Verification Split & Real-Asset Integration Tests (AI vs. GitHub CI)

- **Default AI verification (local WSL2 / cloud Linux / GitHub CI)**: Use `cargo xtask verify` as the single local/AI verification entry point (see root [`AGENTS.md` §1](../../../AGENTS.md) for the authoritative definitions of `--fast`, `--host`, and `--ci`). Unless explicitly requested—or required to prepare assets for `--host`/`--ci`—do not download font/dictionary assets, compile the Mozc dictionary, or cross-compile ARMv7 locally (`--fast` touches no assets; `--host` and `--ci` require the prepared assets under `target/momoji-assets/`).
- **Require-by-default guard (`MOMOJI_REQUIRE_REAL_ASSETS`)**: All real-asset integration tests read `crate::sys_util::real_assets_required_for_tests()` instead of interpreting the flag independently:
  - Unset or set to `1`/`true`/`yes`/`on` (direct `cargo test --workspace`): required files under `target/momoji-assets/` are mandatory; missing files panic immediately. This is the default full-test policy.
  - Set to `0`/`false`/`no`/`off`: explicitly requests partial tests, allowing real-asset tests to skip missing files. Report the result only as partial coverage.
  - Any other set value (including `2` or a typo): panics with the invalid value and accepted inputs; it is never interpreted as false. (The Swash variable-weight integration test lives in `render::font::tests::real_swash_font_variable_weight_integration`.)
- **Real-assets gate (local `--host` / GitHub CI `--ci`)**: Both modes set `MOMOJI_REQUIRE_REAL_ASSETS=1` on the workspace test process (activating the hard-fail guard above) and run the simulator without `--allow-empty-assets`, so missing assets fail instead of silently skipping or falling back. GitHub CI enforces this via `cargo xtask verify --ci` alongside separate ARMv7 packaging. To reproduce the full gate locally on Linux (requires network and `curl`):
  ```bash
  cargo run --release -p xtask -- prepare-assets
  cargo xtask verify --host
  ```

## 4. 32-bit `mmap` Safety & Hand-Written Parsing Boundaries

- `mmap` and binary offset arithmetic in `mozc_dict.rs` must use `AsFd` / `NonNull`, `usize::try_from` (including `isize::MAX` bounds checks), and `checked_add` / `checked_mul`, with a `// SAFETY:` comment on every `unsafe` block.
- Keep user dictionary and learned word-frequency parsing hand-written in TSV without pulling in external frameworks such as `serde` or `rusqlite`; route all persistent writes through `sys_util.rs` for FAT32 atomic writes.