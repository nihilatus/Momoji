# AGENTS.md — `momoji/src/runtime` Lifecycle & Orchestration Guidelines

> Layer 6 runtime orchestration layer: owns asset preflight, the main event loop, sleep/wake sequencing, shutdown persistence retries, and hardware probe reporting. `momoji/src/main.rs` is limited to CLI dispatch and composition root wiring.

## 1. Asset Preflight Before Takeover

- `runtime/preflight.rs::validate_required_assets` must exhaustively match every `AssetId` variant (`#[deny(clippy::wildcard_enum_match_arm)]`), delegate font checks to `SwashFontEngine::validate_font_file` and IME checks to `crate::ime::validate_required_assets` (never import `MozcMmapDictionary` directly here), and never open fbdev, input devices, D-Bus, or persistent user-data files.
- `--probe-wal` requires an explicit isolated absolute `MOMOJI_HOME` outside the production directory (`BaseDirRequirement::IsolatedWalProbe`).

## 2. Sleep, Power & Exit-Code Contracts

- **Abort suspend on flush failure**: `runtime/sleep.rs::run_sleep_cycle_with` calls `flush_and_save_draft_result(false)` first; if `!manuscript_saved()`, it MUST leave the frontlight on, skip `suspend_to_ram`, show a warning notice, and flush `RefreshMode::QualityGc16`.
- **Low-battery exit**: `<= 15%` and not charging sets `ExitReason::LowBattery`. On wake from sleep, skip `resume_frontlight` and redraw; shutdown returns exit code **`42`**. Normal return-to-Kobo returns exit code **`0`**.
- **Never resume Nickel or invoke `reboot`/`poweroff`**: the Rust binary only returns its exit code; launcher scripts own log persistence, final `sync`, and power transitions.
- **Transient log trimming only**: `runtime/sleep.rs::trim_tmp_log_if_needed` may only truncate `/tmp/momoji.log` (never persistent user data).

## 3. Host Testability

- Keep `run_sleep_cycle_with`, `run_event_loop_with`, and `run_shutdown_with` parameterized over `DisplayBackend`, `HardwareBackend`, `RuntimePlatform`, and `RuntimeTimings` so core lifecycle transitions remain unit-testable on host without `/dev/fb0` or real sleeps.
