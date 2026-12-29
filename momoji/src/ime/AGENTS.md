# AGENTS.md — `momoji/src/ime` Japanese IME Guidelines

> This module is a UI-free, hardware-independent offline Japanese IME core (US/JIS layouts, Romaji and fiction punctuation shortcuts, `mmap` Mozc dictionary, Lattice + Viterbi two-stage multi-clause conversion, injected candidate-note hook, and TSV user/learning dictionaries).

## 1. Binary Asset Backward-Compatibility Contract (`KDMD` v1 / `KDCN`)

- The lightweight CI update package `momoji-update` **does not bundle fonts or binary Mozc dictionaries**.
- **Never modify** the magic headers or binary field layouts of `momoji_mozc.bin` (`KDMD` v1) and `momoji_conn.bin` (`KDCN`), or the Mozc POS IDs relied upon by the user dictionary (`1851` common noun, `1921` personal name, plus the extended fiction POS labels in `MOZC_USER_DICT_POS_CHECKS` / `MOZC_USER_DICT_MAX_POS_ID`, defined once in `momoji/src/ime/user_dict/` and imported by `xtask/src/main.rs`).
- If a binary format change is unavoidable, **bump the format version and instruct users to re-download the full `momoji-release`**. Production startup must reject missing, unreadable, malformed, or version-incompatible assets in the pre-Nickel-takeover preflight and must never fall back to `EmptyKkcDictionary`; the NickelMenu failure message includes the full-package requirement and reminders to back up `drafts/`, `dict/user_dict.tsv`, `dict/learned_freq.tsv`, and `dict/learned_bigram.tsv`, and never instructs the user to delete `dict/` or `drafts/`. `EmptyKkcDictionary` remains available only to tests and explicitly asset-free host tooling, not the Kobo production startup path.

## 2. Single Source of Truth for `ImePrefs`, `ImeEngine` & IME DTOs (No Duplicate Caches)

- `ImeEngine`, `ImeLearningStore`, `ImePrefs` (`native_mode`, `keyboard_layout`, `space_width_mode`, `vertical_arrow_mode`), and cross-layer IME DTOs (`ImePhase`, `InlineClauseSpan`, `ImeCandidate`, `ImeRenderState`, `ImeKeyOutcome`, `CommittedMorpheme` / `CommittedClause` with `reading`, `CommittedConversion`, opaque `LearningSaveTask`) are defined centrally in `kernel::ime` (no `ImePrefs` re-export in `ime`; no `std::io` or `PathBuf` in `kernel::ime`). `ImePrefs` is owned solely by `AppConfig.ime`; `momoji.conf` accepts both `japanese_mode` and `native_mode` when parsing and keeps writing `japanese_mode` for backward compatibility.
- `JapaneseImeController` implements `kernel::ImeEngine` (exposing `&self.kkc_engine.user_store` via `learning_store` / `learning_store_mut`) and remains stateless with respect to preferences, reading and writing toggles exclusively via `handle_key(..., &mut ImePrefs, ...)`. `is_mode_toggle_key` and `is_ime_control_key` share the single classification helpers in `ime/controller/` with `handle_key`; never mirror Japanese IME shortcuts in `app/keymap.rs`. `ime/user_dict/` implements `kernel::ImeLearningStore` and stays clock-free (no `std::time::Instant`) — dirty timing lives in `app/persistence/`. `prepare_learning_save` captures dirty files in unigram-then-bigram order inside an opaque `LearningSaveTask` (writing via `sys_util::write_atomic_bytes`, clearing dirty immediately when there is no backing file). `record_selection` / `record_bigram_selection` on `ImeLearningStore` are optional test/replay seeding hooks kept for `momoji/tests/app_replay.rs`.
- `JapaneseImeController.kkc_engine` and `ViterbiKkcEngine.{dictionary, user_store}` are `pub(in crate::ime)`; only `mozc_dict` and `user_dict` remain `pub mod` in `momoji/src/ime/mod.rs` (all other submodules are `pub(crate) mod`).
- Route all preference changes through `WriterApp::update_config` to maintain dirty tracking (flush uncommitted preedit text before switching back to alphanumeric mode from the menu). **Never cache preference fields redundantly in the controller or UI.**

## 3. Real-Asset Integration Tests

- Verification tiers, the asset-download policy, and `MOMOJI_REQUIRE_REAL_ASSETS` semantics are defined in the [`xtask/src/verify.rs`](../../../xtask/src/verify.rs) header (SSOT) and [`docs/environment.md`](../../../docs/environment.md); do not restate them here.
- Every real-asset integration test reads `crate::sys_util::real_assets_required_for_tests()` instead of interpreting the flag itself. Required files live under `target/momoji-assets/` (`cargo run --release -p xtask -- prepare-assets`).
- The Swash variable-weight integration test lives in `render::font::tests::real_swash_font_variable_weight_integration`.

## 4. 32-bit `mmap` Safety & Hand-Written Parsing Boundaries

- `mmap` and binary offset arithmetic in `mozc_dict.rs` follow the root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these) 32-bit rules; dictionary offsets come from untrusted files, so every offset/length is bounds-checked before slicing.
- Keep user dictionary and learned word-frequency parsing hand-written in TSV without pulling in external frameworks such as `serde` or `rusqlite`; route all persistent writes through `sys_util/` for FAT32 atomic writes.

## 5. Evaluation Requirement and Scope Stop Line

- Lattice-cost, learning/bigram-weight, A* pruning, or rewriter-order changes must pass the real-Mozc `tests/fixtures/ime/eval_corpus.tsv` golden corpus and warm-learning-table regression; `MockDict` alone is insufficient.
- Scope is offline fiction bunsetsu conversion only. Do not add live prediction, emoji/symbol expansion, or dynamic online model training.
- Verified upstream Mozc OSS dictionary limitations (non-bugs such as `雨がフル`, `輪廻のハズレ`, cold-start homophones, and missing colloquial hiragana long vowels) live in [`docs/ime-mozc-oss-limitations.md`](../../../docs/ime-mozc-oss-limitations.md); leave them to learning/`user_dict.tsv` and `tier=accuracy` tracking rather than warping global POS weights or rewriting eval targets.

## 6. Key Conversion & Pre-Edit Invariants Index

- **Lattice token SSOT (`viterbi/mod.rs`)**: Stage 1 and Stage 2 share `collect_position_tokens`; add new token sources or change deduplication rules only there.
- **6-state Katakana OOV DP (`viterbi/stage1.rs`)**: `PlainLen1`/`StrongLen1` single-char exit penalties are factored into memoryless states to preserve optimal substructure; keep `kata_oov_six_state_dp_preserves_optimal_substructure` passing.
- **Lazy K-Best A\* (`viterbi/astar.rs`)**: Each pop pushes at most one sibling and one child edge; never add a hard heap-size cap that can starve low-cost stems under high fanout.
- **Learning damping & functional-word exclusion (`viterbi/stage1.rs`, `viterbi/astar.rs`)**: `PosRole::Functional` never receives frequency learning; multi-content-word paths damp system-dictionary unigram boosts so native Mozc collocations stay intact.
- **Stage 2 ranking rules (`viterbi/ranking.rs`)**: Step 3 learned exact matches supplement OOV paths only without overwriting A\* scores or `CandidateMeta`; Step 5 non-OOV Stage-1 paths never overwrite existing Stage-2 candidates; `extra_delta` deduplicates whole-clause vs path-level boosts.
- **`raw_romaji_buf` alignment (`controller/`)**: During `PreEdit`, `replay_pre_edit_romaji(&raw_romaji_buf)` must match `(hiragana_buf, pending_romaji)` across Backspace, sokuon, `n'` canonicalization, and `Esc` fallback.
- **Candidate-note decoupling (`notes.rs`)**: Static homophone glosses live in `momoji/src/lexicon/`, never here. `ViterbiKkcEngine` queries an injected `CandidateNoteProvider` (default `NoopNoteProvider`) only after `user_dict.tsv` custom comments; `app/lexicon_adapter.rs` supplies the `lexicon` adapter.
