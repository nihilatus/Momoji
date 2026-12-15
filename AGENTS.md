# AGENTS.md — Momoji AI 開發護欄與架構規範

> 修改藍牙、`evdev` 輸入、前光、電池、休眠、`fbdev`/`hwtcon` 顯示或儲存相關程式碼前，**必須先閱讀 [`docs/hardware/kobo-clara-bw.md`](docs/hardware/kobo-clara-bw.md)**。該文件為 Kobo Clara BW（韌體 4.46, Linux 4.9.77 ARMv7）實機量測事實，嚴禁以桌機 Linux 或標準 BlueZ 假設覆蓋。

---

## 1. 建置、測試、Lint 與交叉編譯指令

- **執行單元測試（CI Gate）**
  ```bash
  cargo test --workspace
  ```
  - **非目標機行為注意**：`display::FbDev` 在 `#[cfg(any(not(target_os = "linux"), test))]` 下會自動退回 `1072×1448` 記憶體 mock；但在 Linux 開發機直接編譯／執行非 test 的 `cargo run -p momoji` 會連結真實 `/dev/fb0` + `hwtcon` ioctl，無法在一般桌機直接跑畫面。
  - **真字型＋Mozc `mmap` 整合測試陷阱**：`ime::tests::real_mozc_mmap_and_swash_font_integration` 會檢查 `target/momoji-assets/` 是否存在；若未先跑 `xtask`，該測試**不會失敗而是靜默跳過**。修改 `ime/`、`render/font.rs` 或 `xtask/` 時，必須先執行下方資產建置再跑 `cargo test --workspace`。

- **離線建置字型與 Mozc 二進位辭典（需網路與 `curl`）**
  ```bash
  # 本機開發／啟用真資產整合測試（預設輸出至 target/momoji-assets，快取於 target/asset-cache）
  cargo run --release -p xtask -- prepare-assets

  # CI 發行打包路徑
  cargo run --release -p xtask -- prepare-assets --out-dir dist/.adds/momoji/assets

  # 單獨下載驗證字型或單獨編譯 Mozc 辭典
  cargo run -p xtask -- prepare-fonts [--out-dir <dir>]
  cargo run -p xtask -- compile-mozc  [--out-dir <dir>] [--cache-dir <dir>]
  ```

- **Headless 劇本測試與 PNG 截圖驗收工具（`cargo xtask sim`）**
  ```bash
  # 需先建置字型與 Mozc 資產（target/momoji-assets）；預設輸出 PNG、*.dirty.png 與離線 HTML 畫廊至 target/sim-output
  cargo xtask sim

  # 列出內建劇本／僅執行單一或特定劇本
  cargo xtask sim --list
  cargo xtask sim --scenario 02_ime

  # CI / 無資產環境純斷言回歸驗證（使用空字型與內建迷你測試辭典）
  cargo xtask sim --allow-empty-assets --no-png
  ```

- **Format 與 Lint**
  ```bash
  rustfmt --edition 2021 --check <修改的.rs檔>
  cargo clippy --workspace --all-targets
  ```
  - 既有程式碼尚未全庫統一跑過 `cargo fmt --all`，且部分舊檔案仍有既有 Clippy 警告；一般功能或修 Bug 變更請**僅對修改到的檔案執行 `rustfmt`** 並確保變更區域零新增警告，切勿在無關提交中全域格式化污染 diff。

- **Kobo ARMv7 靜態交叉編譯（無外部 C 顯示函式庫、不需 `FBINK_DIR`）**
  - Target：`armv7-unknown-linux-musleabihf`（32-bit musl hard-float 靜態執行檔）。
  - CI 使用 `ghcr.io/cross-rs/armv7-unknown-linux-musleabihf:main` 容器並指定容器內 `*musleabihf-gcc` 為 linker（詳見 `.github/workflows/build-kobo.yml`）：
    ```bash
    CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=arm-linux-musleabihf-gcc \
      cargo build --release -p momoji --target armv7-unknown-linux-musleabihf
    ```

- **實機唯讀診斷與輔助工具**
  - 實機探測（不殺 Nickel、不進主迴圈）：`/mnt/onboard/.adds/momoji/momoji --probe-hw`
  - 產生外部 LLM 單檔脈絡包：`python3 pack_for_llm.py`（輸出至 `target/llm-context-*.md`）

---

## 2. 核心模組邊界與職責分工

- `xtask/`：純建置與驗證期工具（不參與 Kobo 執行期連結）；負責依固定 commit 與 SHA-256 下載日文字型、離線編譯小端序 `mmap` Mozc 辭典（`momoji_mozc.bin` / `momoji_conn.bin`），以及透過 `cargo xtask sim` 驅動 `momoji` 函式庫執行 Headless 劇本斷言與輸出 PNG／Dirty-Rect 疊圖／離線 HTML 驗收畫廊。
- `momoji/scripts/`：由 NickelMenu 以 `cmd_spawn` 非阻塞啟動的系統接管腳本（`start_momoji.sh`），負責關閉 Wi-Fi、終止 `sickel`/`fickel`/`hindenburg`/`nickel`、將執行期 log 導向 `/tmp/momoji.log`，並在退出後截取尾端落盤、`sync` 與依退出碼執行 `reboot`（`0`）或 `poweroff`（`42`）。
- `momoji/src/main.rs`：程序生命週期入口，負責 80ms 視窗批次抽乾 `InputEvent` 合併為單次電子紙刷新、協調 Suspend-to-RAM／軟休眠退避迴圈與退出碼交接。
- `momoji/src/app/`：`WriterApp` 協調狀態機，串接鍵盤／觸控路由、啟動異常復原互動、延遲刪除重排計時，以及草稿／設定／學習詞頻共用的 30 秒靜默持久化排程。
- `momoji/src/config.rs`：`momoji.conf` 的手寫 `key=value` 解析、換行注入過濾與 FAT32 原子存檔，不直接操作硬體或 UI。
- `momoji/src/sys_util.rs`：FAT32 原子寫檔（`.tmp` + `sync_all` + `rename` + 忽略 `InvalidInput`/`Unsupported` 的 `sync_dir`）與布林環境變數／設定字串解析共用 helper，零 `unsafe`。
- `momoji/src/hardware.rs`：封裝 Kobo Clara BW 的 LM3630A 三節點前光混光曲線與電流保護、電量監控、`/sys/power/state` 核心休眠，以及退出時還原 Nickel 初始前光快照。
- `momoji/src/display/`：純 Rust `OwnedFd` + `mmap` 寫入 `/dev/fb0` 並透過 MTK `hwtcon` ioctl 送出局部／閃黑全刷波形更新。
- `momoji/src/input/`：以背景執行緒獨佔（`EVIOCGRAB`）讀取觸控與電源鍵（含 `EVIOCGKEY` 輪詢回退）、統一維護唯讀 `/sys/class/input` 探測與 4 鍵鍵盤判定基準（`KEY_A + KEY_Z + KEY_SPACE + KEY_ENTER`），並自動 `mknod` 修補節點與依世代編號（generation）無競態熱插拔接管 `uhid` 鍵盤（`bluetooth/` 單向依賴此模組）。
- `momoji/src/bluetooth/`：以背景 worker 隔離慢速 D-Bus 操作與有限次數重連狀態機，透過 `mtk/` 操作 `com.kobo.mtk.bluedroid`（含冷啟動喚醒 WMT 晶片）並以 `agent.rs` 匯出配對 Agent。
- `momoji/src/ime/`：無 UI／硬體依賴的離線日文輸入法核心（US/JIS 鍵位、ローマ字與小說符號捷徑、`mmap` Mozc 辭典、Lattice + Viterbi 兩段式連文節轉換、同音語短註、TSV 用戶與學習辭典）。
- `momoji/src/writer/`：以 extended grapheme cluster 對齊的原稿緩衝區（合併式 Undo/Redo）、直橫排禁則與 400 字原稿紙換算、`PhantomDeletionGap` 延遲重排視圖，以及 `.tmp`/`.bak` 原子草稿庫與異常復原。
- `momoji/src/render/`：8-bit 邏輯灰階畫布（`0x00` 黑～`0xFF` 白）、4 向螢幕旋轉正逆投影、`swash` Variable Font 光柵化快取，以及最多拆分為 2 個不相交矩形的 Dirty-Rect 局部刷新規劃。
- `momoji/src/ui/`：無狀態畫面佈局繪製（原稿視圖、底欄選字列、復原對話框、五分頁選單、原生座標休眠畫面）與幾何嚴格對齊的純函式觸控 Hit-Test。

---

## 3. 工具鏈、關鍵依賴與跨架構紅線

- **100% 純 Rust 靜態連結（零外部 C 函式庫）**：
  - Rust Stable、Edition 2021。`momoji` 執行期僅使用 `libc`、`swash`、`unicode-segmentation` 與 `zbus`（必須維持 `default-features = false, features = ["async-io", "blocking-api"]`，不可開啟預設 features 拉入 `tokio`）。
  - **嚴禁新增需要交叉連結 C 函式庫或系統 `.so` 的依賴**（如 `libdbus-sys`、`freetype-sys`、`openssl-sys`、`rusqlite`），亦不要引入 `serde`、`clap`、`anyhow`、`tracing` 等框架；設定檔與 TSV 維持手寫解析，執行期診斷統一輸出至 `eprintln!("[模組標籤] ...")`（僅 `--probe-hw` 報告使用 `println!`）。
- **32-bit ARMv7 vs 64-bit Host 對齊與溢位防護**：
  - 目標機為 32-bit ARMv7（`usize` 與 `libc::c_ulong` 皆為 **4 bytes**，無 swap，可用 RAM ~304 MiB），開發測試機多為 64-bit。
  - Linux `input_event` 在 32-bit 為 **16 bytes**、64-bit 為 **24 bytes**（見 `input/evdev.rs` 的 `cfg!(target_pointer_width = "32")` 分流）。
  - 修改任何 `#[repr(C)]` kernel UAPI 結構（`FbVarScreenInfo`、`FbFixScreenInfo`、`Hwtcon*`、`InputAbsInfo`）時，必須同時維持 32-bit 與 64-bit 的 `size_of` / `offset_of!` 測試斷言。
  - `mmap` 長度、`u64` 檔案大小轉 `usize` 與像素／二進位辭典偏移計算，必須使用 `usize::try_from`、`checked_add`、`checked_mul` 防止 32-bit 截斷或溢位。
- **Grapheme Cluster 文字邊界鐵律**：
  - 所有游標移動、選取、Backspace/Delete 與字數／原稿紙計算必須透過 `unicode-segmentation` 對齊 extended grapheme cluster（見 `writer/cjk_rules.rs`），嚴禁用 `.chars()` 或裸 byte 位移切分（會切壞濁點合成假名、漢字 IVS 異體字選擇符與 ZWJ Emoji）。
- **二進位資產向下相容契約（`KDMD` v1 / `KDCN`）**：
  - CI 產出的輕量更新包 `momoji-update` **不含字型與 Mozc 二進位辭典**。嚴禁擅自更改 `momoji_mozc.bin`（`KDMD` v1）與 `momoji_conn.bin`（`KDCN`）的 magic header、binary 欄位佈局或用戶辭典依賴的 Mozc POS ID（`1851` 一般名詞、`1921` 人名）；若必須變更格式，必須遞增版本號並要求重新下載完整 `momoji-release`，否則僅更新執行檔的裝置會靜默退回 `EmptyKkcDictionary` 失去漢字轉換。

---

## 4. Kobo Clara BW 硬體與系統實測鐵律

1. **無核心 BlueZ 堆疊**：核心 `CONFIG_BT` 未啟用。嚴禁使用 raw HCI socket 或呼叫 `org.bluez`；一律透過 **system** D-Bus 呼叫 `com.kobo.mtk.bluedroid`（冷開機 `/dev/stpbt` 不存在時依 `bluetooth/mtk/radio.rs` 載入 WMT 並確保 `/dev/wmtWifi` 維持關閉）。
2. **`GetManagedObjects` 誤標 `hci0` 的韌體 Bug**：MTK Bluedroid 會把 `/org/bluez/hci0` 放在 `"org.bluez.Device1"` 介面下回傳。過濾遠端裝置時，**必須嚴格要求物件路徑前綴為 `/org/bluez/hci0/dev_` 且後續不含 `/`（排除 GATT 子路徑）**。
3. **禁止依賴 `Device1` 的 `UUIDs`、`ServicesResolved`、`Appearance`、`Alias`**：即使 BLE HID 鍵盤已連線且正常打字，MTK Bluedroid 仍維持 `UUIDs = []`、`ServicesResolved = false`、`Appearance = 0`、`Alias = ""`（且 `Pair()` 剛完成時可能將 `Name` 清空或發生 BLE RPA 位址切換）。
   - 嚴禁以 HID UUID 過濾鍵盤、嚴禁等待 `ServicesResolved == true`、嚴禁呼叫不支援的 `ConnectProfile`。
   - 呼叫 `Pair()` 或 `Connect()` 前**必須先將 `Device1.Trusted` 設為 `true`**。
   - 唯一真實就緒條件為：`Connected == true` **加上** 出現對應的活體 `uhid`/`evdev` 鍵盤節點（`/dev/input/event3+`）。
   - 顯示名稱解析順序：非空 `Alias` → 非空 `Name` → 快取已知 `Name` → `Address`。
4. **Pairing Agent 路徑與 Capability 硬限制**：
   - Nickel 被終止期間由 Momoji 接管 `com.kobo.bluetooth.Agent`，物件路徑必須為大寫 `A` 的 **`/com/kobo/bluetooth/Agent`**，同時匯出 `org.bluez.Agent1` 與 `com.kobo.bluetooth.BroadcastAgent1`（收到 `BroadcastAgentManager1` 的 `RequestConfirmation` / `DisplayPinCode` signal 後須回送 `RequestConfirmed` / `DisplayedPinCode` signal 以喚醒 Bluedroid）。
   - `RegisterAgent` 的 capability **實機僅接受 `"DisplayYesNo"`**（改用 `KeyboardDisplay` 會註冊失敗）。
   - 嚴禁在 NickelMenu `cmd_output` 同步腳本中呼叫 Nickel 擁有的 Agent（會阻塞 Nickel 主執行緒導致 D-Bus 死結）。
5. **無 `/dev/input/by-id`**：實機僅有 `/dev/input/event*` 與 `/dev/input/by-path`。藍牙鍵盤經 `/dev/uhid`（`hid-generic`, bus `0x0005`）動態掛載於 `/dev/input/event3+`；若 `/dev/input/eventN` 缺失或 `st_rdev` major:minor 與 `/sys/class/input/eventN/dev` 不符，須自動 `mknod` 重建。
6. **無 USB OTG Host 支援（硬體限制）**：原廠 DTB 的 `extcon_iddig` 未接 GPIO 且 `CONFIG_USB_MTU3_DEBUG` 關閉，`USB_HOST` 恆為 `0`。**嚴禁實作有線 USB OTG 鍵盤或軟體切換 Host 模式。**
7. **`/var/*` 極小 tmpfs 禁寫**：`/var/log` 與 `/var/lib` 僅 **16 KB** tmpfs，嚴禁寫入任何日誌或狀態；暫存與即時 log 一律放 `/tmp`（219 MB，休眠前自動裁切 `/tmp/momoji.log`），持久化資料一律放 `/mnt/onboard/.adds/momoji/`。
8. **FAT32（`/mnt/onboard`）原子寫盤與目錄 fsync 例外**：
   - `/mnt/onboard` 為 `vfat`（無 POSIX 執行權限位元；所有 `.sh` 必為 Unix `LF` 換行並由 `/bin/sh` 啟動）。
   - 所有 `/mnt/onboard` 持久化寫入（草稿、設定、學習詞頻）必須採用：寫入 `.tmp` → `File::sync_all()` → `fs::rename()` 覆蓋正式檔 → `sync_dir()`；**且 `sync_dir()` 對父目錄呼叫 `sync_all()` 時必須將 `ErrorKind::InvalidInput` 與 `ErrorKind::Unsupported` 視為成功忽略**（FAT32 不支援目錄 fsync，不忽略會導致實機永遠存檔失敗）。
9. **LM3630A 雙通道前光電流安全與寫入順序**：
   - 必須同時控制 `lm3630a_led`（`0..100`）、`lm3630a_leda`（冷白）與 `lm3630a_ledb`（暖黃），嚴禁選用無效的 `mxc_msp430.0` 或不存在的 `color` 節點。
   - 依 `docs/hardware/kobo-clara-bw.md` 的實測亮度錨點對 `ln(brightness_pct)` 插值混光，並強制守住 **`leda <= 251`、`ledb <= 254`、相對總電流 `<= 1.08`（絕對禁止雙通道同時寫入 `255`）**。
   - **寫入順序鐵律**：
     - 目標亮度 > 0 且主亮度值有變：先寫 `led`（硬體會將通道重設為純白），緊接著寫 `leda` 再寫 `ledb`。
     - 目標亮度 > 0 且僅改色溫：**只寫 `leda` 再寫 `ledb`**（重寫 `led` 會造成白光閃爍）。
     - 亮度 0% 時調整色溫：只更新軟體狀態，**嚴禁寫入非零 `leda`/`ledb`**（寫入非零通道會繞過 `led=0` 直接發光）。
     - 關燈或休眠：依序清零 **`leda=0` → `ledb=0` → `led=0`**（避免硬體殘留舊通道值）。

---

## 5. 執行期迴圈與系統交接不變量

- **單次電子紙刷新前合併佇列 & 主執行緒零阻塞**：慢速 I/O（D-Bus、`evdev` 讀取）必須留在背景執行緒透過 `mpsc` 通訊。主迴圈最多等待 80ms 取得首筆事件後，必須 `try_recv()` 抽乾佇列並以 `RefreshMode::merge`（`ForceFull > QualityGc16 > FastDu > None`）合併為**單次** `render_and_flush`。
- **邏輯畫布與原生座標正逆對稱**：所有排版、UI 繪製與觸控 Hit-Test 一律在旋轉後的邏輯座標（`logical_w × logical_h`）上運算；僅在送入 Framebuffer 前（`GrayCanvas::project_to_native`）與接收觸控時（`native_touch_to_logical`）轉換原生 `1072×1448` 座標，兩者必須嚴格互為反函數。
- **30 秒共用靜默落盤與休眠防掉稿**：草稿、設定、學習詞頻共用首次變髒時間 `dirty_since`，滿 30 秒才由 `flush_all_dirty` 批次寫盤（若內容還原至與已存檔相同則自動清除 dirty 跳過寫盤）。**進入休眠前若原稿落盤失敗，必須中止休眠並留在前景提示使用者。**
- **Nickel 前景接管與退出碼協定**：`start_momoji.sh` 啟動時會徹底終止 Nickel（非 `SIGSTOP` 暫停），程式內不可嘗試恢復 Nickel。退出碼 `0` = 乾淨重開機回 Kobo、退出碼 `42` = 低電量（`<= 15%` 且未充電）存檔關機；當環境變數 `MOMOJI_MANAGED_LAUNCHER=1` 時，Rust 程序只執行 `std::process::exit(code)`，由啟動腳本 `EXIT` trap 統一完成 `/tmp/momoji.log` 落盤、`sync` 與 `reboot`/`poweroff`。

---

## 6. 專案標準寫法與歷史遺留收斂方向

- **D-Bus 刻意雙軌制（勿強行統一）**：
  - `bluetooth/agent.rs` 使用純 Rust `zbus` 長駐匯出 Pairing Agent 並監聽 Signal。
  - `bluetooth/mtk/` 控制指令刻意保留透過 `dbus_cli.rs` 呼叫外部 `dbus-send` 子行程，以便在 MTK Bluedroid 卡死時能直接 `child.kill()` 實施硬逾時與合作式取消。**請勿將 `mtk/` 控制呼叫改寫為無法中途強制中斷的阻塞式 `zbus` 呼叫。**
- **底層系統 I/O 與安全封裝標準**：
  - 系統層 `mmap` / fd / FFI 程式碼（`display/fbdev.rs`、`ime/mozc_dict.rs`、`input/evdev.rs`）統一以 `std::os::fd::{OwnedFd, BorrowedFd, AsFd}`、`std::ptr::NonNull` 與 `usize::try_from`（含 `isize::MAX` 邊界檢查）實作，且每個 `unsafe` 區塊／實作皆附上說明安全前置條件的 `// SAFETY:` 註解。
  - FAT32 原子寫檔流程（`sync_dir`、`write_atomic_with`、`write_atomic_bytes`、`append_path_suffix`）與布林字串／環境變數解析（`parse_bool_str`、`env_bool`、`env_flag_enabled`）集中於 `momoji/src/sys_util.rs`；僅 `writer/drafts.rs::write_and_replace_target` 保留兩階段異常復原流程（`.tmp.save` → `.bak` → `.tmp` → 正式檔）並共用 `sync_dir`。
- **IME 偏好設定單一來源**：`japanese_mode`、`keyboard_layout`、`space_width_mode`、`vertical_arrow_mode` 由 `ime::ImePrefs` 定義並統一收斂於 `AppConfig.ime` 單一持有；`JapaneseImeController` 對偏好設定保持無狀態，僅透過 `handle_key(..., &mut ImePrefs, ...)` 讀取與回寫切換結果。所有設定異動一律經由 `WriterApp::update_config` 維護 dirty 追蹤（選單切回英數時須先 flush 未確定組字），禁止在控制器或 UI 重複快取偏好欄位。
- **鍵盤熱插拔事件單一化**：`input/watcher.rs` 統一僅發送 `InputEvent::KeyboardLifecycleChanged { active_name, lifecycle }`（涵蓋 `ReaderAttached`、`InputObserved`、`Disconnected`）；主迴圈統一經由 `WriterApp::handle_keyboard_lifecycle_changed` 處理狀態切換、提示與藍牙通知，軟休眠迴圈則僅追蹤其 `active_name` 更新（不觸發藍牙指令或畫面刷新）。
- **顯示層強型別介面與 `hwtcon` 數值不可變紅線**：顯示層統一以單一 `FbDev` 欄位、`Waveform` enum 與 `DisplayError` 封裝，不再使用中繼魔術整數 `i32` 或混用 `-1`/errno；**絕對不可更動 `display/hwtcon.rs` 中已於實機驗證的 ioctl 編號、`#[repr(C)]` UAPI struct 佈局與 `HWTCON_WAVEFORM_MODE_*` / `UPDATE_MODE_*` 硬體常數數值**。
