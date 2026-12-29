# AGENTS.md — `momoji/src/runtime` Lifecycle & Orchestration Guidelines

> Layer 6 runtime orchestration layer: owns asset preflight, the main event loop, sleep/wake sequencing, shutdown persistence retries, and hardware probe reporting. `momoji/src/main.rs` is limited to CLI dispatch and composition root wiring.

## 1. Asset Preflight Before Takeover

- `runtime/preflight.rs::validate_required_assets` must exhaustively match every `AssetId` variant (`#[deny(clippy::wildcard_enum_match_arm)]`), delegate font checks to `SwashFontEngine::validate_font_file` and IME checks to `crate::ime::validate_required_assets` (never import `MozcMmapDictionary` directly here), and never open fbdev, input devices, D-Bus, or persistent user-data files.
- `--probe-wal` requires an explicit isolated absolute `MOMOJI_HOME` outside the production directory (`BaseDirRequirement::IsolatedWalProbe`).

## 2. Sleep, Power & Exit-Code Contracts

- **Abort suspend on flush failure**: `runtime/sleep.rs::run_sleep_cycle_with` calls `flush_and_save_draft_result(false)` first; if `!manuscript_saved()`, it MUST leave the frontlight on, skip `suspend_to_ram`, show a warning notice, and flush `RefreshMode::QualityGc16`.
- **Low-battery exit**: `<= caps.low_battery_exit_pct` (`15%` on Kobo) and not charging sets `ExitReason::LowBattery` via `DeviceState::is_low_battery_exit_below`. On wake from sleep, skip `resume_frontlight` and redraw; shutdown returns exit code **`42`**. Normal return-to-home (`format_returning_to_home(caps.device_name)`) returns exit code **`0`**.
- **Never resume Nickel or invoke `reboot`/`poweroff`**: the Rust binary only returns its exit code; launcher scripts own log persistence, final `sync`, and power transitions.
- **Transient log trimming only**: `runtime/board/kobo_clara_bw.rs::trim_tmp_log_if_needed` may only truncate `/tmp/momoji.log` (never persistent user data).

## 3. Host Testability & Board Boundary

- Keep `run_sleep_cycle_with`, `run_event_loop_with`, `run_shutdown_with`, `base_dir_or_exit_with_default`, and `run_probe_hw` (`pub`) parameterized over `DisplayBackend`, `HardwareBackend`, `RuntimePlatform` (`pub`), and `RuntimeTimings` (`pub`) so core lifecycle transitions remain unit-testable on host without `/dev/fb0` or real sleeps and forkable across Linux E-Ink boards. `schedule_startup_bluetooth_if_enabled`, `sleep.rs`, and `shutdown.rs` skip BT startup/suspend/shutdown waits when `!caps.has_bluetooth`.
- `DeviceCapabilities` (including `device_name`) lives in `kernel/device.rs` and is re-exported by `runtime/board/mod.rs` and `runtime/mod.rs`; Kobo Clara BW's `KoboRuntimePlatform`, `KOBO_CAPABILITIES`, `KOBO_DEFAULT_BASE_DIR`, `KOBO_RUNTIME_TIMINGS`, FAT32 kernel tz sync, MTK `bt_suspend_ack_timeout`, and `open_display`/`detect_hardware`/`spawn_input`/`spawn_bluetooth` live in `runtime/board/kobo_clara_bw.rs`. `main.rs` wires `platform.capabilities()` into `WriterApp::set_device_capabilities` and invokes `run_event_loop_with` / `run_shutdown_with` directly.
- Host/target idle & frame performance monitoring (`/proc/*`, `libc::sysconf`) lives in `runtime/perf.rs` (`PerfIdleMonitor`), never in `app/`.
