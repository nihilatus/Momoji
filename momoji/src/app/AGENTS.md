# AGENTS.md — `momoji/src/app` Orchestration Guidelines

> This module is the sole orchestration layer: `WriterApp` state machine, key/touch dispatch, workspace modes, timers, persistence scheduling, and `render_and_flush`. Lower modules define facts and algorithms, `ui/` only renders — boundaries are in [`docs/developer-map.md` §1](../../../docs/developer-map.md) and enforced by `dep_rule()` in [`momoji/tests/arch_deps.rs`](../../../momoji/tests/arch_deps.rs) (do not copy the allowlist here). Cross-module runtime-loop and suspend invariants are in root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these).

## 1. State Ownership & the Single Config Entry Point

- `WriterApp` owns the cross-module runtime state (workspace documents/panes, display, persistence, and menu sub-states). `ui/` stays stateless and consumes models/snapshots; `writer` buffers do not schedule saves; the IME controller executes conversion but neither edits documents nor caches preferences.
- Route **every** preference change through `WriterApp::update_config`, which keeps dirty tracking in sync and bumps the display epoch only when the config actually changed. `ImePrefs` values live solely in `AppConfig.ime` — never cache preference fields in the controller or UI (see [`../ime/AGENTS.md`](../ime/AGENTS.md) §2). IME outcomes are applied to the buffer here, never inside `ime/`.

## 2. Key Dispatch Purity & Focus Priority

- `keymap::resolve_key` is a pure `stroke -> KeyDecision` table and **never touches `WriterApp`**; execution of the resulting command/edit stays in `keyboard.rs`, `outline.rs`, and `diff_mode.rs`. IME-boundary strokes are only classified here (`is_ime_control_key`) and executed by `ime::JapaneseImeController::handle_key`.
- There is one focus priority (`InputContext`): pairing modal > overlay menu > recovery modal > outline list > editor. New modes/contexts must slot into this ordering deliberately — do not add ad-hoc priority checks in the execution handlers.
- Stroke logging uses key-name labels only (`format_key_stroke`), never resolved printable text, so manuscript content cannot leak into logs.

## 3. Refresh Merging & Timer Order

- Handlers return a `RefreshMode`; the sole merge definition is `RefreshMode::merge` in `app/mod.rs`. Do not implement a second merge or re-prioritization elsewhere; main-loop event coalescing follows root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these).
- `tick_timers` ordering is semantic: apply completed background saves first (non-blocking poll), then Bluetooth events, phantom-gap reflow, notice expiry, and display retry, with layout refinement and autosave last. Do not reorder autosave ahead of save-completion handling. Intermediate layout-refinement batches never repaint; only a converged page-count change requests a refresh, and never under a modal.

## 4. Persistence Scheduling (App Side)

- Scheduling policy lives here; `writer/save_worker.rs` only executes one in-flight job. `tick_autosave` aggregates due sources via `effective_dirty_since()` and submits a single job gated on the worker not being busy; background mode never falls back to a synchronous main-thread flush.
- Forced flushes (`flush_all_dirty`) must drain any in-flight background job before flushing synchronously and must propagate failure. The pre-suspend data-loss guard is defined in root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these); never swallow a flush result.
- The stretched learning-only period for large learned stores (constants in `persistence.rs`) exists to avoid rewriting a large `learned_freq.tsv` on FAT32 at the normal cadence; forced flushes ignore that period. Documents undone back to their saved content clear dirty in place instead of forcing writes.

## 5. Workspace Anti-Split-Brain Invariant

- Panes reference documents by `DocumentId`; two panes opened on the same `draft_id` always resolve to the same `DocumentId` and **share one buffer instance**. `DocumentState` owns per-file state (buffer, dirty marker, save-error, read-only); `PaneState` owns per-window state (cursor/selection, viewport, layout cache, phantom gap).
- Same-document panes keep independent cursors: the shared buffer's cursor/selection mirrors the *active* pane, and the inactive pane's cursor is translated through `BufferEdit`s (`sync_pane_with_document`). Never give two panes private buffer copies of the same draft.

## 6. Logical-Coordinate Boundary

- Apply the logical/native coordinate contract in root [`AGENTS.md` §3](../../../AGENTS.md#3-global-invariants-not-fully-test-enforced--read-these) at app rendering and hit-testing boundaries; do not introduce ad-hoc coordinate conversions.
- When extending render inputs, pass an owned snapshot (as `PaneRenderSnapshot` does) so the render model never borrows `WriterApp` across canvas/font mutation.
- `app/frame_prep.rs` converts `ImeRenderState` into neutral `writer::InlineOverlayInput` DTOs, drives `writer::prepare_visible_window`, and builds `DiffRenderContext` by borrowing only `&Workspace` before calling the pure read-only `ui::render_writer_body` / `ui::render_writer_screen` APIs.
