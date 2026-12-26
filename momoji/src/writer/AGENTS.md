# AGENTS.md — `momoji/src/writer` Document Model & Persistence Guidelines

> This module is the document-model and persistence core: paragraph tree and editing buffer, grapheme/typesetting rules, layout, drafts, WAL, and the background save worker. It does not draw pixels, emit display updates, or schedule when saves happen — scheduling belongs to `app/` (see [`docs/developer-map.md` §1](../../../docs/developer-map.md)). The grapheme and FAT32 rules in root [`AGENTS.md` §3](../../../AGENTS.md) apply here in full.

## 1. Sole Draft Write Path & WAL Format Contract

- **One write path only**: every save (synchronous, background worker, backup recovery) must go through `drafts/mod.rs::write_snapshot_to_disk`. Never add a second draft writer or modify a main `.txt`/`.md` file in place; non-draft atomic writes and storage paths follow root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these).
- **WAL binary contract (`wal/`)**: the append-only WAL is live on-device data, not a cache. **Never modify** the `MMJWAL01` / `MMJWAL02` magics or the header/frame CRC layout — sibling readers and startup reconciliation in `drafts/` depend on them bit-for-bit. The main file is rewritten only by atomic compaction; compaction invalidates all prior WAL frames, after which the slab is either reset in place for the next epoch or removed. If a format change is unavoidable, bump the version and reconcile/migrate existing WALs. `wal/` is split into `mod`, `format`, `storage` (`WriteSlabFrameArgs` / test-only `AppendWalFrameArgs`), `replay`, and `probe`.
- **Power-loss semantics**: a torn or corrupt tail frame stops WAL parsing there and every previously validated frame is kept. Do not "repair" a WAL by skipping past a bad frame.
- Size/compaction thresholds are defined once as constants in `wal/mod.rs`; consumers in `app/` must reference those constants instead of restating literals.

## 2. Document Model Invariants

- `paragraph_tree/` (`mod`, `hash`, `node`, `snapshot`, `snapshot_diff`, `stream`, `tree`) splits paragraphs **only at `\n`** (`nl_len` 0/1/2 for final/`\n`/`\r\n`), so no grapheme cluster spans a leaf boundary and per-paragraph metrics sum exactly to whole-text metrics. Updates path-copy only the spine, making snapshots O(1). Preserve `DocHash` semantics — paragraph sequence only, identical to the streaming computation over normalized file bytes — when touching tree or hash code.
- `para_idx` is coordinate-space dependent: never pass a paragraph-tree `para_idx` directly to layout-cache APIs. Bridge tree paragraphs through `start_byte` and `PaneLayoutCache::byte_to_para`; only the returned layout-space `para_idx` may be used with `paragraph_info` / `ensure_paragraph_layout_buf`.
- Undo history has a step cap and a byte budget (`MAX_UNDO_STEPS` / `MAX_UNDO_BYTES` in `buffer/mod.rs`) to bound editor memory on the target. The byte budget is soft: preserve the minimum-step and newest-step guarantees in `buffer/history.rs::enforce_undo_budget`, and never enforce a hard cap by dropping the last undoable operation. Do not raise these limits casually or retain whole-document copies; snapshots and streaming write requests carry O(1) snapshots, never a full `String`. `buffer/` is split into `mod`, `history`, `edit`, and `section`.

## 3. Grapheme & Typesetting SSOT (`cjk_rules/`)

- Apply the root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these) grapheme contract through `cjk_rules/` (`mod`, `roles`, `grapheme`, `word`, `metrics`); do not add local cursor or grid-boundary logic that bypasses it.
- The single `char_roles` classification (`cjk_rules/roles.rs`) drives kinsoku, hanging punctuation, inseparable pairs, small-kana and upper-right shifts, and vertical rotation. Extend roles there — never duplicate character lists that can drift apart. The variation-selector predicate has its sole definition in `sys_util` and is re-exported here.
- `cjk_rules/metrics.rs` (`measure_projected_paragraph`, `measure_single_paragraph`, `compute_genko_grid`, `measure_text`) routes paragraph bodies through `inline_text::project_paragraph` (zero-copy `Cow::Borrowed` in Plain mode) while keeping `utf8_bytes` strictly on raw bytes.

## 4. Layout Parity, Inline Projection & Measurer Decoupling

- Measure text only through `kernel::TextMeasurer` (implemented directly by `render::SwashFontEngine`). This module must not depend on `render`, `config`, or `ime` — the allowlist is solely `dep_rule()` in [`momoji/tests/arch_deps.rs`](../../../momoji/tests/arch_deps.rs); do not copy it here.
- `inline_text/` (`mod`, `model`, `codec`, `edit`) is the sole per-paragraph inline-annotation / explicit-Ruby projection layer (`InlineRun::Plain` / `InlineRun::Ruby`, strict `｜base《reading》` codec, external boundary stops, `PlannedParagraphEdit`, `extract_lookup_target`, aligned to paragraph-relative raw bytes). `from_runs` validates invariants with release-checked `assert!`; `visible_segments()` / `visible_clusters()` carry explicit raw byte spans so `layout/{vertical,horizontal}.rs` and `diff/inline.rs` never slice across skipped markup bytes. **`DocHash`, `byte_len`, and `\n` paragraph splitting must always operate on normalized raw bytes and never pass through `inline_text`.** `.index.tsv` (`# momoji-draft-index-v1`) stays at `v1` until Ruby syntax is actually activated in production and alters visible counts (then bump to `v2`).
- `diff/` (`mod`, `tree`, `inline`, `cache`, `nav`) projects paragraph bodies via `inline_text::project_paragraph` for Tier-2 inline diffs (`diff_projected_paragraph_inline_with_stats`) and returns `InlineDiffPerfStats` explicitly (no `thread_local!`). The entire `writer/` module is locked free of `thread_local!` and mutable global state by `repo_hygiene` Check 15.
- `layout/` consolidates the former `layout.rs` and `layout_cache.rs` into focused submodules (`model`, `vertical`, `horizontal`, `index`, `index_edit`, `cache`, `cursor`), reserving optional `AnnotationTrack` and `LayoutKey::ruby_scale_permille` seams (`None` / `0` in Plain mode) with zero heap allocation.
- Production cursor movement uses `PaneLayoutCache::move_cursor_*` (with `HorizontalCursorMoveArgs`) in `layout/cursor.rs`. The whole-text `move_cursor_horizontal` / `move_cursor_vertical_rl` in `layout/tests/` are test-only references. Cached and uncached paths share the projected paragraph core and must never diverge on kinsoku / Western-word rules — keep whole-text adapters thin wrappers over that core.
- The vertical path never measures glyphs: it passes no measurer (the `VerticalNoopMeasurer` placeholder is never invoked). Do not wire glyph measuring into vertical layout.

## 5. Save-Worker Execution Boundary

- `save_worker.rs` is a single background thread that owns no editor state: at most one `SaveJob` is in flight, its parts execute draft → learning → config, and each part reports its own `io::Result` via one `SaveJobDone`. Callers gate submission on `is_busy()` and drain completions before any synchronous save or draft switch. When to save is `app/persistence/` policy; this module only executes.

## 6. Viewport & Window Preparation (`viewport/`)

- `viewport/` owns `WriterViewport`, `BodyInsets` (shared page-margin geometry so `writer` and `ui` derive identical `rows_per_col` / `max_width`), `TransientOverlay` (neutral `InlineOverlayInput` / `InlineClauseSpan` DTOs so `writer` never depends on `ime`), and `prepare_visible_window`, which converges the visible layout window and materializes every visible non-overlay paragraph (with `overflow_layouts` fallback if LRU item-cap eviction triggers) before read-only `ui/` rendering.
