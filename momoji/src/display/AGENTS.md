# AGENTS.md — `momoji/src/display` 電子紙顯示模組規範

> 修改本目錄前，**必須先閱讀 [`docs/hardware/kobo-clara-bw.md` §4](../../../docs/hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend)**。本模組以純 Rust 直接操作 `/dev/fb0` 與 MTK `hwtcon` ioctl（無任何外部 C 顯示函式庫）。

## 1. `hwtcon.rs` 數值不可變紅線

- **絕對不可更動** `display/hwtcon.rs` 中已於 Kobo Clara BW 實機驗證的：
  - ioctl 編號（`FBIOGET_VSCREENINFO`、`FBIOGET_FSCREENINFO`、`HWTCON_SEND_UPDATE`、`HWTCON_WAIT_FOR_UPDATE_SUBMISSION`、`HWTCON_WAIT_FOR_UPDATE_COMPLETE`）
  - `#[repr(C)]` UAPI 結構佈局（`HwtconRect`、`HwtconUpdateMarkerData`、`HwtconUpdateData`）
  - `HWTCON_WAVEFORM_MODE_*` 與 `UPDATE_MODE_*` 硬體常數數值

## 2. 強型別介面與 32/64-bit ABI 斷言

- 顯示層統一以單一 `FbDev` 欄位、`Waveform` enum 與 `DisplayError` 封裝，**不再使用中繼魔術整數 `i32` 或混用 `-1` / errno**。
- 修改任何 `#[repr(C)]` kernel UAPI 結構（`FbVarScreenInfo`、`FbFixScreenInfo`、`Hwtcon*`）時，**必須同時維持 32-bit（ARMv7 `c_ulong` = 4 bytes）與 64-bit Host 的 `size_of` / `offset_of!` 測試斷言**。

## 3. `mmap` / `ioctl` 安全封裝標準

- `fbdev.rs` 統一使用 `std::os::fd::{OwnedFd, BorrowedFd, AsFd}`、`std::ptr::NonNull` 與 `usize::try_from`（含 `isize::MAX` 邊界檢查）、`checked_mul` / `checked_add` 防止 32-bit 截斷與溢位。
- 每個 `unsafe` 區塊／實作皆必須附上說明安全前置條件的 `// SAFETY:` 註解，並確保 `Drop` 先 `munmap` 再釋放 `OwnedFd`。

## 4. 非目標機與測試行為

- `display::FbDev` 在 `#[cfg(any(not(target_os = "linux"), test))]` 下會自動退回 `1072×1448` 記憶體 mock。
- 在一般 Linux 開發機直接編譯／執行非 test 的 `cargo run -p momoji` 會連結真實 `/dev/fb0` + `hwtcon` ioctl，無法在桌機直接跑畫面（畫面驗證請使用 `cargo xtask sim`）。
