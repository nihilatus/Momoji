# AGENTS.md — Momoji AI 開發護欄與架構規範

> [`docs/hardware/kobo-clara-bw.md`](docs/hardware/kobo-clara-bw.md) 是本專案唯一的硬體與 OS 實測事實來源（SSOT；Kobo Clara BW 韌體 4.46, Linux 4.9.77 ARMv7）。修改藍牙、`evdev` 輸入、前光、電池、休眠、`fbdev`/`hwtcon` 顯示或儲存前**必須先閱讀**，嚴禁以桌機 Linux 或標準 BlueZ 假設覆蓋，並同步遵守下方索引表中的子模組 `AGENTS.md`。

---

## 1. 建置、測試、Lint 與診斷指令

- **AI 預設驗證策略（本機 Windows／雲端環境）**：**僅執行靜態語法與排版檢查**，不需在本機下載字型／辭典資產、編譯 Mozc 辭典或執行 ARMv7 交叉編譯：
  - 語法／型別檢查：`cargo check --workspace --all-targets`
  - Format 檢查：`rustfmt --edition 2021 --check <修改的.rs檔>`（既有程式碼尚未全域格式化且含舊警告，**僅對改動檔執行 `rustfmt`**，切勿 `cargo fmt --all`；檢查 `mod.rs` 時改用 `rustfmt --edition 2021 --check < momoji/src/.../mod.rs` 以免遞迴掃描未修改子模組）
  - 選用 Lint：`cargo clippy --workspace --all-targets`（確保變更區零新增警告）
- **GitHub CI 完整實測與發行把關**（[`.github/workflows/build-kobo.yml`](.github/workflows/build-kobo.yml)）：完整真資產測試與 ARMv7 靜態打包全數交由 GitHub CI 執行：
  - `test-host` 建置或命中快取（`target/momoji-assets`、`target/asset-cache`）後，執行 `MOMOJI_REQUIRE_REAL_ASSETS=1 cargo test --workspace` 與真資產 `cargo xtask sim --no-png`；`build-kobo-armv7` 還原同一組資產快取並產出 ARMv7 發行包。
  - 當 `MOMOJI_REQUIRE_REAL_ASSETS=1` 時，`ime::tests::real_mozc_mmap_and_swash_font_integration`、`ui::writer_view::tests::vertical_rl_preserves_nfd_kana_dakuten_and_ivs_clusters` 與 `ui::tests::ui_symbols_and_rendered_screens_are_covered_by_gothic_font` 若缺少 `momoji_mozc.bin`、`momoji_conn.bin`、`NotoSerifJP-VF.ttf` 或 `NotoSansJP-VF.ttf` 任一資產將直接 `panic!` 失敗；未設定該環境變數時，本機 `cargo test --workspace` 仍維持缺資產即跳過之友善行為（詳見 [`momoji/src/ime/AGENTS.md`](momoji/src/ime/AGENTS.md)）。
  - 注意：Linux 桌機非 test 執行 `cargo run -p momoji` 會連結真實 `/dev/fb0`（詳見 [`momoji/src/display/AGENTS.md`](momoji/src/display/AGENTS.md)）。
- **參考指令（本機手動複現／CI 內部使用）**：
  - 建置字型與 Mozc 辭典（需網路與 `curl`；預設輸出 `target/momoji-assets`，快取 `target/asset-cache`；CI 由 `test-host` 建置快取並與 `build-kobo-armv7` 共用）：
    ```bash
    cargo run --release -p xtask -- prepare-assets                                  # 建置真資產（本機複現／CI test-host）
    cargo run --release -p xtask -- prepare-assets --out-dir dist/.adds/momoji/assets # 直接輸出至發行打包目錄
    cargo run -p xtask -- prepare-fonts [--out-dir <dir>]
    cargo run -p xtask -- compile-mozc  [--out-dir <dir>] [--cache-dir <dir>]
    ```
  - 真資產單元測試與 Headless 劇本測試（預設輸出 PNG、`*.dirty.png`、離線 HTML 畫廊至 `target/sim-output`）：
    ```bash
    MOMOJI_REQUIRE_REAL_ASSETS=1 cargo test --workspace # CI Gate：缺真資產即 panic!
    cargo xtask sim                                 # 需已建置 target/momoji-assets（CI 執行 --no-png）
    cargo xtask sim --list                          # 列出內建劇本
    cargo xtask sim --scenario 02_ime               # 執行單一劇本
    cargo xtask sim --allow-empty-assets --no-png   # 選用：無資產純斷言回歸（空字型＋迷你測試辭典）
    ```
  - Kobo ARMv7 靜態交叉編譯（由 CI `build-kobo-armv7` 執行；`armv7-unknown-linux-musleabihf`，零外部 C 顯示庫、不需 `FBINK_DIR`；CI 使用 `ghcr.io/cross-rs/armv7-unknown-linux-musleabihf:main` 並自動偵測容器內 `*musleabihf-gcc`，詳見 [`.github/workflows/build-kobo.yml`](.github/workflows/build-kobo.yml)）：
    ```bash
    CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=arm-linux-musleabihf-gcc \
      cargo build --release -p momoji --target armv7-unknown-linux-musleabihf
    ```
  - 實機診斷與輔助：唯讀探測（不殺 Nickel、不進主迴圈）`/mnt/onboard/.adds/momoji/momoji --probe-hw`；產生外部 LLM 脈絡包 `python3 pack_for_llm.py`（輸出至 `target/llm-context-*.md`）。

---

## 2. 模組地圖與子模組 `AGENTS.md` 索引

| 模組路徑 | 職責邊界 | 專屬規範 / 硬體指標 |
| :--- | :--- | :--- |
| `xtask/` | 建置／驗證期工具（不參與 Kobo 執行期）：SHA-256 下載字型、編譯小端序 `mmap` Mozc 辭典（`momoji_mozc.bin`/`momoji_conn.bin`）與 `cargo xtask sim` | 辭典格式與 POS ID（`1851`/`1921`）契約見 [`ime/AGENTS.md`](momoji/src/ime/AGENTS.md) |
| `momoji/scripts/` | NickelMenu `cmd_spawn` 非阻塞接管腳本（`start_momoji.sh`）：關 Wi-Fi、終止 `sickel`/`fickel`/`hindenburg`/`nickel`、log 導向 `/tmp/momoji.log`，退出時落盤尾端、`sync` 並依退出碼 `reboot`/`poweroff` | — |
| `momoji/src/main.rs` | 生命週期入口：80ms 批次抽乾合併刷新、Suspend-to-RAM／軟休眠退避迴圈、退出碼交接 | — |
| `momoji/src/app/` | `WriterApp` 協調狀態機：鍵盤／觸控路由、異常復原互動、延遲刪除重排計時、30 秒共用靜默持久化排程 | — |
| `momoji/src/config.rs` | `momoji.conf` 手寫 `key=value` 解析、換行注入過濾與 FAT32 原子存檔，不直接操作硬體或 UI | — |
| `momoji/src/sys_util.rs` | 零 `unsafe` 共用 helper：FAT32 原子寫檔與布林環境變數／設定字串解析 | 見 [`kobo-clara-bw.md` §1, §6](docs/hardware/kobo-clara-bw.md) |
| `momoji/src/hardware.rs` | LM3630A 三節點前光混光與電流保護、電量監控、`/sys/power/state` 休眠、退出還原 Nickel 初始前光快照 | 見 [`kobo-clara-bw.md` §4](docs/hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) |
| `momoji/src/display/` | 純 Rust `OwnedFd` + `mmap` 寫入 `/dev/fb0` 並透過 MTK `hwtcon` ioctl 局部／閃黑全刷 | [`display/AGENTS.md`](momoji/src/display/AGENTS.md) |
| `momoji/src/input/` | `EVIOCGRAB` 背景讀取觸控／電源鍵（含 `EVIOCGKEY` 回退）、`/sys/class/input` 探測與 4 鍵基準、`mknod` 修補、generation 熱插拔 `uhid` 鍵盤 | [`input/AGENTS.md`](momoji/src/input/AGENTS.md) |
| `momoji/src/bluetooth/` | 背景 worker 隔離 D-Bus 與有限次重連，經 `mtk/` 操作 `com.kobo.mtk.bluedroid`（含冷啟動 WMT）並以 `agent.rs` 匯出配對 Agent | [`bluetooth/AGENTS.md`](momoji/src/bluetooth/AGENTS.md) |
| `momoji/src/ime/` | 無 UI／硬體依賴之離線日文輸入法（US/JIS、ローマ字與小說符號捷徑、`mmap` Mozc、Viterbi 連文節、同音語短註、TSV 用戶／學習辭典） | [`ime/AGENTS.md`](momoji/src/ime/AGENTS.md) |
| `momoji/src/writer/` | Extended grapheme cluster 原稿緩衝（合併式 Undo/Redo）、直橫排禁則與 400 字原稿紙換算、`PhantomDeletionGap` 延遲重排、`.tmp`/`.bak` 原子草稿庫 | — |
| `momoji/src/render/` | 8-bit 邏輯灰階畫布（`0x00` 黑～`0xFF` 白）、4 向旋轉正逆投影、`swash` Variable Font 快取、最多 2 個不相交矩形 Dirty-Rect | — |
| `momoji/src/ui/` | 無狀態繪製（原稿視圖、底欄選字列、復原／配對對話框、五分頁選單、原生座標休眠畫面）與幾何對齊之純函式 Hit-Test | — |

---

## 3. 全域工具鏈、架構與儲存紅線

- **100% 純 Rust 靜態連結**：Rust Stable、Edition 2021。`momoji` 執行期僅用 `libc`、`swash`、`unicode-segmentation` 與 `zbus`（必須維持 `default-features = false, features = ["async-io", "blocking-api"]`，不可開啟預設 features 拉入 `tokio`）。**嚴禁新增 C/`.so` 依賴**（如 `libdbus-sys`、`freetype-sys`、`openssl-sys`、`rusqlite`）及 `serde`/`clap`/`anyhow`/`tracing`；設定檔與 TSV 維持手寫解析，診斷統一 `eprintln!("[模組標籤] ...")`（僅 `--probe-hw` 報告用 `println!`）。
- **32-bit ARMv7 vs 64-bit Host**：目標機為 32-bit ARMv7（`usize`/`libc::c_ulong` = **4 bytes**，無 swap，可用 RAM ~304 MiB）。修改任何 `#[repr(C)]` kernel UAPI 結構必維持 32/64-bit `size_of`/`offset_of!` 斷言；`mmap` 長度、`u64` 檔長與偏移計算必用 `usize::try_from`（含 `isize::MAX`）、`checked_add`/`checked_mul`；系統層 FFI（`display/fbdev.rs`、`ime/mozc_dict.rs`、`input/evdev.rs`）統一 `OwnedFd`/`BorrowedFd`/`AsFd`、`NonNull` 與每處 `unsafe` 附 `// SAFETY:`。
- **Grapheme Cluster 邊界鐵律**：所有游標移動、選取、Backspace/Delete 與字數／原稿紙計算必須經 `unicode-segmentation`（`writer/cjk_rules.rs`），嚴禁 `.chars()` 或裸 byte 位移切分（會切壞濁點合成假名、IVS 異體字選擇符與 ZWJ Emoji）。
- **儲存與 FAT32 原子寫盤**：嚴禁寫入 `/var/log`、`/var/lib`（16 KB tmpfs）；暫存與即時 log 放 `/tmp`（休眠前自動裁切 `/tmp/momoji.log`）；持久化放 `/mnt/onboard/.adds/momoji/`（`vfat` 無 POSIX `+x`，`.sh` 必為 Unix `LF` 並由 `/bin/sh` 啟動）。原子寫檔（`sync_dir` 忽略 `InvalidInput`/`Unsupported`、`write_atomic_with`、`write_atomic_bytes`、`append_path_suffix`）與布林解析（`parse_bool_str`、`env_bool`、`env_flag_enabled`）集中於 `sys_util.rs`；僅 `writer/drafts.rs::write_and_replace_target` 保留 `.tmp.save` → `.bak` → `.tmp` → 正式檔兩階段復原並共用 `sync_dir`（見 [`kobo-clara-bw.md` §1, §6](docs/hardware/kobo-clara-bw.md)）。
- **單檔硬體紅線（`hardware.rs`）與明確非目標**：LM3630A 雙通道前光必須強制守住 **`leda <= 251`、`ledb <= 254`、相對總電流 `<= 1.08`（嚴禁雙通道同時寫 `255`）**，忽略無效的 `mxc_msp430.0` 與不存在的 `color` 節點；完整混光曲線、四情境寫入順序與喚醒重試**必先閱讀 [`kobo-clara-bw.md` §4](docs/hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend)**。USB OTG Host 為硬體不支援項目（見 [§5](docs/hardware/kobo-clara-bw.md#5-usb-otg--wired-keyboard--explicitly-unsupported-non-goal)），嚴禁實作有線 USB 鍵盤或軟體切換 Host 模式。

---

## 4. 執行期迴圈與系統交接不變量

- **80ms 事件合併與主執行緒零阻塞**：慢速 I/O（D-Bus、`evdev`）留在背景執行緒經 `mpsc` 通訊；主迴圈最多等 80ms 取得首筆事件後必 `try_recv()` 抽乾並以 `RefreshMode::merge`（`ForceFull > QualityGc16 > FastDu > None`）合併為單次 `render_and_flush`。
- **邏輯畫布與原生座標正逆對稱**：排版、繪製與 Hit-Test 一律在旋轉後的邏輯座標運算；僅於進出硬體時經 `GrayCanvas::project_to_native` 與 `native_touch_to_logical`（`1072×1448`）轉換，兩者須嚴格互為反函數。
- **30 秒共用靜默落盤與休眠防掉稿**：草稿、設定、學習詞頻共用 `dirty_since`，滿 30 秒由 `flush_all_dirty` 批次寫盤（還原至已存檔內容則自動清 dirty 跳過寫盤）；**進入休眠前若原稿落盤失敗，必中止休眠並留在前景提示使用者**。
- **Nickel 前景接管與退出碼協定**：`start_momoji.sh` 啟動時徹底終止 Nickel（非 `SIGSTOP`），程式內不可嘗試恢復 Nickel；退出碼 `0` = 重開機回 Kobo、`42` = 低電量（`<= 15%` 且未充電）存檔關機；`MOMOJI_MANAGED_LAUNCHER=1` 時 Rust 僅呼叫 `std::process::exit(code)`，由腳本 `EXIT` trap 統一完成 `/tmp/momoji.log` 尾端落盤、`sync` 與 `reboot`/`poweroff`。
