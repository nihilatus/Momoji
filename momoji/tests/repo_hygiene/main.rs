//! Repository hygiene guard (pure `std` lexer from `momoji-test-support`, no external crates).
//!
//! Like `arch_deps.rs`, this test locates the workspace root from
//! `CARGO_MANIFEST_DIR` and builds every path with `Path`/`PathBuf`.
//! All hosts are Linux (local WSL2 / cloud AI / GitHub Actions Ubuntu).
//! It enforces:
//!
//! 1. `momoji` direct runtime dependencies stay on the allowlist
//!    (`libc`, `swash`, `unicode-segmentation`, `zbus`) and `zbus` keeps
//!    `default-features = false` with `async-io` + `blocking-api`.
//! 2. FAT32 / cross-OS file hygiene (protects Kobo FAT32 `/mnt/onboard`
//!    and files copied across systems, including from Windows hosts):
//!    no forbidden file name characters (`<>:"/\|?*`), trailing
//!    dots/spaces, reserved device names, same-dir case-only collisions,
//!    or symlinks; text files carry no UTF-8 BOM and no CRLF.
//! 3. Root `Cargo.toml` `rust-version` matches `rust-toolchain.toml`
//!    `channel`.
//! 4. Relative Markdown links in every `AGENTS.md` / `README.md` and
//!    every Markdown file under `docs/` resolve.
//!    (Fenced code blocks, HTML comments, external URLs, and pure
//!    `#anchor` links are skipped; `#anchor` suffixes are stripped.)
//! 5. Non-test, non-comment string literals in `momoji/src/` never
//!    reference `/var/log`, `/var/lib`, or `/var/run`.
//! 6. Non-test Rust code uses the central `MOMOJI_*` env registry rather than
//!    raw names outside `sys_util/env.rs`; registry entries are unique and documented.
//! 7. Non-test `momoji/src/` uses no blanket `allow`: no inner
//!    `#![allow(...)]` attribute (whitespace-insensitive) and no
//!    `allow(warnings)` / `allow(clippy::all)` anywhere in an
//!    attribute list (including `cfg_attr(...)` and multi-item
//!    lists). Pinpoint allows such as
//!    `#[allow(clippy::too_many_arguments)]` remain permitted.
//! 8. Repo paths in check-4 Markdown resolve; link `#fragment`s match heading slugs.
//! 9. `lib.rs` keeps the Linux-only `compile_error!` guard.
//! 10. CI push / pull-request path filters cover root guidance, README, docs,
//!     and the LLM context packer.
//! 11. Root `AGENTS.md` (`ROOT_AGENTS_MD_MAX_BYTES`) and `docs/developer-map.md` (`DEVELOPER_MAP_MAX_BYTES`) stay within their byte budgets.
//! 12. Non-test runtime code in `momoji/src/` performs direct file writes
//!     (`fs::write`, `fs::copy`, `File::create`/`File::create_new`/
//!     `File::options`, `OpenOptions::new`, `fs::rename`,
//!     `.sync_all()`/`.sync_data()`) only in the allowlisted
//!     designated paths: the `sys_util` atomic-write helpers, the WAL
//!     append/slab contract, the sole draft write path and recovery
//!     adoption in `writer/drafts/`, `/tmp` log trimming in
//!     `runtime/board/kobo_clara_bw.rs`, and
//!     device-node writers (sysfs, `/proc`, `/dev/fb0`, `/dev/wmtWifi`).
//!     Persistent data otherwise goes through `sys_util` atomic helpers
//!     (FAT32 has no directory `fsync`; see SSOT §1/§6).
//! 13. Non-test product-line ratchet: files stay at or below 750
//!     product lines in `momoji/src/` (no legacy exemptions) and 700 in
//!     `xtask/src/`; legacy oversized `xtask` files may only shrink
//!     (`LEGACY_MAX_LINES_XTASK`).
//! 14. `clippy::too_many_arguments` allow/expect ratchet in non-test
//!     `momoji/src/` (locked at 0; stale entries fail).
//! 15. Pure, asset, locale, config, render, writer, IME, lexicon, and view layers
//!     (`kernel/`, `sys_util/`, `assets/`, `locale/`, `config`, `render/`,
//!     `writer/`, `ime/`, `lexicon/`, `ui/`) ban `thread_local!`, `static mut`,
//!     and `static` items containing interior mutability (read-only
//!     `OnceLock<T>` is allowed).
//! 16. Pure view layer (`ui/`) forbids `&mut` references (including
//!     lifetime-qualified `&'a mut` and `dyn`/`impl` trait objects) to
//!     business/cache/viewport types (`WriterViewport`, `PaneLayoutCache`,
//!     `WriterDocumentBuffer`, `JapaneseImeController`, `ImeEngine`,
//!     `DraftRepository`, `InlineDiffCache`).
//!
//! `unsafe` safety documentation and `println!` usage are enforced separately
//! by Clippy through `momoji/Cargo.toml` and `clippy.toml`.

mod common;
mod deps_toolchain;
mod docs_scripts;
mod file_hygiene;
mod layer_guards;
mod parser_tests_files;
mod parser_tests_source;
mod ratchets;
mod source_guards;
