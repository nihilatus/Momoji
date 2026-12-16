# AGENTS.md — `momoji/src/display` E-Ink Display Module Guidelines

> Before modifying this directory, **you MUST read [`docs/hardware/kobo-clara-bw.md` §4](../../../docs/hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend)**. This module drives `/dev/fb0` and MTK `hwtcon` ioctls directly in pure Rust (zero external C display libraries).

## 1. Immutable `hwtcon.rs` Hardware Constants

- **Never alter** the values in `display/hwtcon.rs` empirically verified on Kobo Clara BW:
  - ioctl request codes (`FBIOGET_VSCREENINFO`, `FBIOGET_FSCREENINFO`, `HWTCON_SEND_UPDATE`, `HWTCON_WAIT_FOR_UPDATE_SUBMISSION`, `HWTCON_WAIT_FOR_UPDATE_COMPLETE`)
  - `#[repr(C)]` UAPI struct layouts (`HwtconRect`, `HwtconUpdateMarkerData`, `HwtconUpdateData`)
  - `HWTCON_WAVEFORM_MODE_*` and `UPDATE_MODE_*` hardware constant values

## 2. Strongly Typed Interface & 32/64-bit ABI Assertions

- Encapsulate the display layer strictly through a single `FbDev` field, the `Waveform` enum, and `DisplayError`. **Do not reintroduce intermediate magic `i32` values or mix `-1` with errno.**
- Whenever modifying any `#[repr(C)]` kernel UAPI struct (`FbVarScreenInfo`, `FbFixScreenInfo`, `Hwtcon*`), **preserve both 32-bit (ARMv7 `c_ulong` = 4 bytes) and 64-bit Linux host (LP64) `size_of` / `offset_of!` test assertions**.

## 3. `mmap` / `ioctl` Safety Standards

- `fbdev.rs` must consistently use `std::os::fd::{OwnedFd, BorrowedFd, AsFd}`, `std::ptr::NonNull`, `usize::try_from` (including `isize::MAX` bounds checks), and `checked_mul` / `checked_add` to prevent 32-bit truncation and overflow.
- Every `unsafe` block or impl must carry a `// SAFETY:` comment documenting its preconditions, and `Drop` must call `munmap` before releasing `OwnedFd`.

## 4. Non-Target Host & Test Behavior

- Under `#[cfg(any(not(target_os = "linux"), test))]`, `display::FbDev` automatically falls back to an in-memory `1072x1448` mock.
- Compiling and running non-test `cargo run -p momoji` on a standard Linux desktop links targets the real `/dev/fb0` + `hwtcon` ioctls and cannot render on desktop (use `cargo xtask sim` for visual verification).
