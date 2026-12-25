# AGENTS.md — `momoji/src/input` Input & `evdev` Module Guidelines

> Before modifying this directory, **you MUST read [`docs/hardware/kobo-clara-bw.md` §3](../../../docs/hardware/kobo-clara-bw.md#3-input--evdev--virtual-input-nodes) and [§5](../../../docs/hardware/kobo-clara-bw.md#5-usb-otg--wired-keyboard--explicitly-unsupported-non-goal)**.

## 1. Exclusive Grab & Power-Key Polling Fallback

- Read the touchscreen and power key exclusively via `EVIOCGRAB` on background threads and report events to the main thread over `mpsc` (non-blocking main thread).
- If `EVIOCGRAB` cannot be acquired on the power key, automatically fall back to `EVIOCGKEY` polling (see `watcher/`).

## 2. 32-bit ARMv7 vs. 64-bit `evdev` ABI & Safety Standards

- Linux `input_event` is **16 bytes** on 32-bit and **24 bytes** on 64-bit; preserve the `cfg!(target_pointer_width = "32")` branch in `input/evdev/mod.rs` (Linux syscalls live in `input/evdev/linux.rs`; there is no non-Linux fallback — non-Linux hosts are rejected by the `compile_error!` guard in `momoji/src/lib.rs`).
- When modifying `#[repr(C)]` structs (`InputAbsInfo`) or `evdev` ioctl numbers, preserve 32/64-bit `size_of` / `align_of` / ioctl value test assertions.
- Build mock `sysfs` test paths with `std::path::Path`/`PathBuf` (avoiding hardcoded OS separators) and keep committed fixtures symlink-free; runtime-created test symlinks inside `TestSandbox` are created unconditionally (no platform cfg gates; all hosts are Linux).

## 3. Unified `/sys/class/input` Probing, 4-Key Baseline & `mknod` Repair

- The device has no `/dev/input/by-id` (only `/dev/input/event*` and `/dev/input/by-path`). Centralize all device probing in `sysfs.rs` and `discovery.rs` via read-only `/sys/class/input` scanning.
- Keyboard detection must use the unified **4-key baseline** (`KEY_A + KEY_Z + KEY_SPACE + KEY_ENTER`); never hardcode `eventN` numbers or regress to the legacy 3-key baseline.
- Bluetooth keyboards attach via `/dev/uhid` (`hid-generic`, bus `0x0005`) at `/dev/input/event3+`. If `/dev/input/eventN` is missing or its `st_rdev` (major:minor) disagrees with `/sys/class/input/eventN/dev`, automatically recreate it via `mknod`.

## 4. Generation-Based Hotplug & Unified Event Protocol

- `input/watcher/` (`mod`, `registry`, `keyboard_reader`) uses generation IDs for race-free `uhid` keyboard hotplug takeover (when closing an old reader, release `EVIOCGRAB` and the FD before removing it from the registry).
- Emit keyboard lifecycle transitions **exclusively via `InputEvent::KeyboardLifecycleChanged { active_name, lifecycle }`** (covering `ReaderAttached`, `InputObserved`, and `Disconnected`):
  - The main loop handles state transitions, user prompts, and Bluetooth notifications centrally in `WriterApp::handle_keyboard_lifecycle_changed`.
  - The soft-suspend loop tracks `active_name` updates only and must not trigger Bluetooth commands or screen refreshes.

## 5. Module Boundaries & Explicit Non-Goals

- **Decoupled HID probing**: `input/sysfs.rs` remains the sole `/sys/class/input` SSOT implementing `kernel::HidProbe` (`SysfsHidProbe`). `bluetooth/` receives `Arc<dyn HidProbe>` from `main.rs` and must never depend directly on `input/`; this module must never depend on `bluetooth/`.
- **No USB OTG Host support**: Kobo Clara BW hardware does not support USB OTG Host (see `kobo-clara-bw.md` §5). **Never implement wired USB OTG keyboards or software Host-mode switching.**
