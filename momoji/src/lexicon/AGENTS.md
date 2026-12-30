# AGENTS.md — `momoji/src/lexicon` Offline Lexicon & Synonym Guidelines

> This module is a UI-free, hardware-independent, read-only Layer 3 offline lexicon engine (meaning/gloss lookup, multi-group synonyms, optional `MMLX` v2 `mmap` binary store, and built-in static homophone tables).

## 1. Strict Isolation from `ime/`

- `lexicon/` may depend only on `kernel`, `sys_util`, and `assets` (enforced by `dep_rule()` in [`momoji/tests/arch_deps.rs`](../../../momoji/tests/arch_deps.rs)).
- **Never** import `crate::ime` from `lexicon/` (even inside `#[cfg(test)]`), and never let `ime/` import `crate::lexicon`. Wiring between the two happens strictly in `momoji/src/app/lexicon_adapter.rs` via `ime::CandidateNoteProvider`.
- Keep `lexicon/` free of mutable global or thread-local state (enforced by `repo_hygiene` Check 15); read-only single-init `OnceLock<T>` is allowed.

## 2. Optional `MMLX` v2 `mmap` Format & 32-bit Safety

- `AssetId::LexiconDict` (`assets/lexicon/momoji_lexicon.bin`, magic `MMLX`, version `2`) is **optional** (`required: false`) and must never block `--check-assets`, alter `golden-manifest.txt`, or modify `KDMD`/`KDCN`.
- `MMLX` v2 allows duplicate `(headword, reading)` dictionary entries, maps `headword -> [group_id]` many-to-many via a sorted index table, stores synonym member `surface`/`reading`/`usage`, and keeps group-level `usage_notes`. Build locally from Yomitan ZIPs via `cargo run --release -p xtask -- compile-lexicon`.
- `LexiconStore::open` uses `sys_util::ByteBacking::mmap_file`; `open_optional` returns `Ok(None)` only for `ErrorKind::NotFound` and propagates corruption or I/O errors.
- Follow the root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these) 32-bit rules: convert header lengths/counts via `usize::try_from` (checking `isize::MAX`), compute every offset and size with `checked_add`/`checked_mul`, validate every string slice and UTF-8 boundary on read, and never panic on malformed offsets.

## 3. Built-in Static Homophone Tables

- `homophone/data_core.rs` and `homophone/data_literary.rs` hold the curated `(yomi, surface, note)` entries backing `StaticHomophoneLexicon`. Keep every submodule at or below 600 product lines.
- Cross-verification against the real Mozc dictionary lives in `momoji/src/app/tests/lexicon.rs::real_mozc_cross_checks_every_static_homophone_entry` (not inside `lexicon/` or `ime/`, preserving bidirectional isolation).

## 4. Optional `MMZY` v1 Zhuyin Reverse-Lookup Index

- `AssetId::ZhuyinIndex` (`assets/lexicon/momoji_zhuyin.bin`, magic `MMZY`, version `1`) is **optional** (`required: false`) and must never block `--check-assets`, alter `golden-manifest.txt`, or modify `KDMD`/`KDCN`.
- Sections: 40-byte header + sorted 12B syllables (`Sec1`) + 8B postings (`Sec2`) + 16B entries (`Sec3`) + 20B kanji-length-sorted skeleton index (`Sec4`) + UTF-8 blob (`Sec5`). Build locally via `cargo run --release -p xtask -- compile-zhuyin [--lexicon <momoji_lexicon.bin>]`.
- `ZhuyinStore::open_optional` returns `Ok(None)` only for `ErrorKind::NotFound` and propagates corruption/I/O errors. Validate all counts/offsets with `usize::try_from` and `checked_add`/`checked_mul`, keep search bounded (`MAX_SEARCH_PROBES`), and never panic on malformed files.
