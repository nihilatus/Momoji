# AGENTS.md — `momoji/src/input` 輸入與 `evdev` 模組規範

> 修改本目錄前，**必須先閱讀 [`docs/hardware/kobo-clara-bw.md` §3](../../../docs/hardware/kobo-clara-bw.md#3-input--evdev--virtual-input-nodes) 與 [§5](../../../docs/hardware/kobo-clara-bw.md#5-usb-otg--wired-keyboard--explicitly-unsupported-non-goal)**。

## 1. 獨佔讀取與電源鍵輪詢回退

- 觸控螢幕與電源鍵於背景執行緒以 `EVIOCGRAB` 獨佔讀取並透過 `mpsc` 回報主執行緒（主執行緒零阻塞）。
- 電源鍵若無法取得 `EVIOCGRAB`，必須自動啟用 `EVIOCGKEY` 輪詢回退（見 `watcher.rs`）。

## 2. 32-bit ARMv7 vs 64-bit `evdev` ABI 與安全標準

- Linux `input_event` 在 32-bit 為 **16 bytes**、64-bit 為 **24 bytes**，必須維持 `input/evdev.rs` 的 `cfg!(target_pointer_width = "32")` 分流。
- 修改 `#[repr(C)]` 結構（`InputAbsInfo`）或 `evdev` ioctl 編號時，必須維持 32/64-bit 的 `size_of` / `align_of` / ioctl 數值測試斷言。
- fd 與 FFI 統一使用 `OwnedFd` / `BorrowedFd` / `AsFd` 與 `// SAFETY:` 註解。

## 3. 統一 `/sys/class/input` 探測、4 鍵基準與 `mknod` 修補

- 實機無 `/dev/input/by-id`（僅有 `/dev/input/event*` 與 `/dev/input/by-path`）；所有裝置探測統一收斂於 `sysfs.rs` 與 `discovery.rs`，以唯讀 `/sys/class/input` 掃描。
- 鍵盤判定統一使用 **4 鍵基準**（`KEY_A + KEY_Z + KEY_SPACE + KEY_ENTER`），不可寫死 `eventN` 編號或退回舊 3 鍵基準。
- 藍牙鍵盤經 `/dev/uhid`（`hid-generic`, bus `0x0005`）掛載於 `/dev/input/event3+`；若 `/dev/input/eventN` 缺失或 `st_rdev`（major:minor）與 `/sys/class/input/eventN/dev` 不符，必須自動 `mknod` 重建。

## 4. Generation 熱插拔與單一事件協定

- `input/watcher.rs` 依世代編號（generation）進行無競態熱插拔接管 `uhid` 鍵盤（關閉舊 reader 時須先釋放 `EVIOCGRAB` 與 fd 再自註冊表移除）。
- 鍵盤生命週期事件**統一僅發送 `InputEvent::KeyboardLifecycleChanged { active_name, lifecycle }`**（涵蓋 `ReaderAttached`、`InputObserved`、`Disconnected`）：
  - 主迴圈統一經由 `WriterApp::handle_keyboard_lifecycle_changed` 處理狀態切換、提示與藍牙通知。
  - 軟休眠迴圈僅追蹤其 `active_name` 更新，不觸發藍牙指令或畫面刷新。

## 5. 模組邊界與明確非目標

- **單向依賴**：`bluetooth/` 單向依賴本模組；本模組嚴禁反向依賴 `bluetooth/`。
- **無 USB OTG Host 支援**：Kobo Clara BW 硬體不支援 USB OTG Host（見 `kobo-clara-bw.md` §5），**嚴禁實作有線 USB OTG 鍵盤或軟體切換 Host 模式**。
