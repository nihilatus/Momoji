# AGENTS.md — `momoji/src/app` Orchestration Guidelines

> This module is the sole orchestration layer: `WriterApp` state machine, key/touch dispatch, workspace modes, timers, persistence scheduling, and `render_and_flush`. Lower modules define facts and algorithms, `ui/` only renders — boundaries are in [`docs/developer-map.md` §1](../../../docs/developer-map.md) and enforced by `dep_rule()` in [`momoji/tests/arch_deps.rs`](../../../momoji/tests/arch_deps.rs) (do not copy the allowlist here). Cross-module runtime-loop and suspend invariants are in root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these).

## 1. State Ownership & the Single Config Entry Point

- `WriterApp` (zero `pub` fields; constructed via `WriterAppDeps` with `ime: Box<dyn ImeEngine>`) owns cross-module runtime state through private fields (`ime`/`ime_mut`, `drafts`/`drafts_mut`, `bt`/`bt_mut` exposed as minimal accessors) and encapsulated sub-coordinators whose internal fields stay private: `workspace/` (`Workspace` anti-split-brain owner), `persistence/` (`PersistenceState`), `display/` (`DisplayState` + `frame_prep.rs`), `menu/` (`MenuOverlayState`), and `surfaces/` (`ActiveModal` single-table static dispatcher). `ui/` stays stateless and consumes models/snapshots; `writer` buffers do not schedule saves; the IME engine executes conversion but neither edits documents nor caches preferences.
- Route **every** preference change through `WriterApp::update_config`, which keeps dirty tracking in sync and bumps the display epoch only when the config actually changed. `ImePrefs` values live solely in `AppConfig.ime` — never cache preference fields in the controller or UI (see [`../ime/AGENTS.md`](../ime/AGENTS.md) §2). IME outcomes are applied to the buffer here, never inside `ime/`.

## 2. Key Dispatch Purity & Focus Priority

- `keymap::resolve_key` is a pure `stroke -> KeyDecision` table and **never touches `WriterApp`**; execution of the resulting command/edit stays in `keyboard/` (`mod.rs`, `commands.rs`, `direct_edit.rs`, `ime_bridge.rs`), `surfaces/`, `outline.rs`, and `diff_mode.rs`. IME-boundary strokes are classified solely by `ImeEngine::is_mode_toggle_key` / `is_ime_control_key` into `EditorKeyCaps` and `should_log_key` (no language-specific IME keys hardcoded in `keymap.rs`), and executed by `ImeEngine::handle_key`.
- There is one focus priority (`ActiveModal::PRIORITY_ORDER` / `InputContext`): `Pairing > OverlayMenu > Recovery > EditorOverlay > OutlineList > Editor`. Every modal lives under `surfaces/{mod,pairing,overlay_menu,recovery,editor_overlay,furigana_edit,lexicon_overlay}.rs`, registers once in `define_modals!` (which derives `RENDER_ORDER` as the reverse of `PRIORITY_ORDER`), and exposes plain `pub(super) fn` handlers returning explicit `ModalKeyResult` (`Consumed` / `CloseOnly` / `CloseAndForward`) and `ModalTouchResult` (`Consumed` / `Closed` / `Outside`). `OverlayMenu` closes and forwards plain keys (`CloseAndForward`) to `OutlineList`/`Editor` underneath with `RefreshMode::ForceFull`.
- Core enum dispatch sites (`ActiveModal`, `InputContext`, `ModalKeyResult`, `ModalTouchResult`, `KeyDecision`, `AppCommand`, `WorkspaceMode`, `MenuTab`, `MenuTouchAction`, `PairingDialogAction`, `RecoveryDialogAction`) carry `#[deny(clippy::wildcard_enum_match_arm)]` so changes to modals (including the current `EditorOverlay` `FuriganaEdit` / `Lexicon` surfaces) fail to compile until every dispatch site is handled.
- Render order is `ActiveModal::RENDER_ORDER` (`EditorOverlay -> Recovery -> OverlayMenu -> Pairing`), executed solely by `WriterApp::render_active_modals` from `display/overlays.rs::render_overlays_and_flush`. `Recovery` suppresses itself in the render stack while `OverlayMenu` is open; `Pairing` renders above whichever backdrop is visible.
- Stroke logging uses key-name labels only (`format_key_stroke`), never resolved printable text, so manuscript content cannot leak into logs.

## 3. Refresh Merging & Timer Order

- Handlers return a `RefreshMode`; the sole merge definition is `RefreshMode::merge` in `app/mod.rs`. Do not implement a second merge or re-prioritization elsewhere; main-loop event coalescing follows root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these).
- `tick_timers` ordering is semantic: apply completed background saves first (non-blocking poll), then Bluetooth events, phantom-gap reflow, notice expiry, and display retry, with layout refinement and autosave last. Do not reorder autosave ahead of save-completion handling. Intermediate layout-refinement batches never repaint; only a converged page-count change requests a refresh, and never under a modal.

## 4. Persistence Scheduling (App Side)

- Scheduling policy lives here; `writer/save_worker.rs` only executes one in-flight job. `tick_autosave` aggregates due sources via `effective_dirty_since()` and submits a single job gated on the worker not being busy; background mode never falls back to a synchronous main-thread flush.
- Forced flushes (`flush_all_dirty`) must drain any in-flight background job before flushing synchronously and must propagate failure. The pre-suspend data-loss guard is defined in root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these); never swallow a flush result.
- The stretched learning-only period for large learned stores (constants in `persistence/scheduler.rs`) exists to avoid rewriting a large `learned_freq.tsv` on FAT32 at the normal cadence; forced flushes ignore that period. Documents undone back to their saved content clear dirty in place instead of forcing writes.

## 5. Workspace Anti-Split-Brain Invariant

- Panes reference documents by `DocumentId`; two panes opened on the same `draft_id` always resolve to the same `DocumentId` and **share one buffer instance**. All `Workspace` fields (`documents`, `panes`, `active_pane`, `mode`, `outline_cache`) are private: anti-split-brain document lifecycle flows exclusively through `open_or_reuse_clean_document`, `replace_or_add_clean_document`, `add_clean_document_from_tree`, `assign_document_to_pane`, and `close_unreferenced_documents` in `workspace/mod.rs`. `DocumentState` (`workspace/document.rs`) owns per-file state; `PaneState` (`workspace/pane.rs`) owns per-window state.
- Same-document panes keep independent cursors: the shared buffer's cursor/selection mirrors the *active* pane, and the inactive pane's cursor is translated through `BufferEdit`s (`workspace/sync.rs::sync_pane_with_document`). Never give two panes private buffer copies of the same draft.

## 6. Logical-Coordinate Boundary

- Apply the logical/native coordinate contract in root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these) at app rendering and hit-testing boundaries; do not introduce ad-hoc coordinate conversions.
- When extending render inputs, pass an owned snapshot (as `PaneRenderSnapshot` does) so the render model never borrows `WriterApp` across canvas/font mutation.
- `app/display/frame_prep.rs` borrows `kernel::ImeRenderState` / `kernel::InlineClauseSpan` directly into `writer::InlineOverlayInput`, drives `writer::prepare_visible_window`, and precomputes read-only `ui::PreparedDiffMarks` via `Workspace::split_diff_prep_parts_mut` (including Tier-2 inline ranges through `&mut InlineDiffCache`) before calling the pure read-only `ui::render_writer_body` / `ui::render_writer_screen` APIs.
