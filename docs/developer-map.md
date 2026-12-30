# Developer Map — Momoji 模組地圖

> 本文件是非權威導覽地圖，不是 SSOT；與 SSOT／程式碼衝突時以其為準。只記錄模組職責、跨模組呼叫路徑與任務起始檔案，不列完整符號清單、行號、常數數值或重構紀錄（上限 24 KiB，由 `repo_hygiene` 強制執行）。

## 1. 每個模組負責什麼、不負責什麼

頂層 16 模組定義於 `momoji/src/lib.rs`，為單向 7 層 DAG：Layer 0 `kernel` → Layer 1 `sys_util` / `assets` / `locale` → Layer 2 `display` / `hardware` / `input` / `bluetooth` → Layer 3 `config` / `render` / `writer` / `ime` / `lexicon` → Layer 4 `ui` → Layer 5 `app` → Layer 6 `runtime`。依賴邊界以 `dep_rule()` 為 SSOT，各模組 `mod.rs` 的 `//!` 契約頭標明 `Layer | 唯一職責 | 禁止事項 | 擴充接縫`。

| 模組 | 負責（Layer 與關鍵子目錄） | 不負責（核心邊界） | 先讀 |
| :--- | :--- | :--- | :--- |
| `kernel`（`momoji/src/kernel/`） | Layer 0：跨層純領域型別、共用預設常數與核心 trait（`ImeEngine`、`TextMeasurer`、`HidProbe`、BT 狀態列舉、按鍵與排版 enum／DTO） | 零內部依賴、零 I/O、零可變全域狀態、零 UI 文案 | [kernel/mod.rs](../momoji/src/kernel/mod.rs) |
| `assets`（`momoji/src/assets/mod.rs`） | Layer 1：純宣告式資產 Manifest（`AssetId`、`AssetSpec`、相對路徑、必填旗標與魔數常數） | 不驗證或載入檔案、不呼叫上層引擎 | [assets/mod.rs](../momoji/src/assets/mod.rs) |
| `locale`（`momoji/src/locale/`） | Layer 1：編譯期靜態 UI 文案表（`pub use ja as active;` 單一切換點，子檔位於 `ja/`） | 零 I/O、零可變全域狀態、僅供 `ui`／`app`／`runtime` 匯入 | [locale/mod.rs](../momoji/src/locale/mod.rs) |
| `sys_util`（`momoji/src/sys_util/`） | Layer 1：原子寫入與目錄同步（`atomic.rs`）、env registry（`env.rs`）、LRU、`mmap`（`ByteBacking`）、perf 格式化、時區同步 | 不做領域策略、不持有狀態、不產生 UI 文案 | [environment.md](environment.md) |
| `display`（`momoji/src/display/`） | Layer 2：`/dev/fb0` 與 MTK `hwtcon` UAPI／ioctl（`EinkDisplay::draw_gray`、`Waveform`） | 不排版面、不量字、不管前光；只收已投影原生像素 | [display/AGENTS.md](../momoji/src/display/AGENTS.md)、[硬體 SSOT §4](hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) |
| `hardware`（`momoji/src/hardware/`） | Layer 2：前光（`frontlight.rs`、`lm3630a.rs`）、硬體偵測、電池遙測與 `suspend_to_ram`（`power.rs`） | 不碰 framebuffer、不決定退出時機 | [硬體 SSOT §4](hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) |
| `input`（`momoji/src/input/`） | Layer 2：背景執行緒讀 evdev（`watcher/`）、觸控校正、sysfs 探測與 `SysfsHidProbe`、Linux keycode 映射與電源鍵 | 不配對藍牙、不詮釋快捷鍵語意、不支援 USB OTG | [input/AGENTS.md](../momoji/src/input/AGENTS.md)、[硬體 SSOT §3](hardware/kobo-clara-bw.md#3-input--evdev--virtual-input-nodes) |
| `bluetooth`（`momoji/src/bluetooth/`） | Layer 2：`BluetoothService` worker 與 `BtCommand`／`BtEvent`、`NullBluetoothBackend`、MTK Bluedroid 雙軌 D-Bus（`mtk/`）、重連與配對狀態機 | 不依賴 `input`／`locale`、不畫配對對話框、不用標準 BlueZ 假設 | [bluetooth/AGENTS.md](../momoji/src/bluetooth/AGENTS.md)、[硬體 SSOT §2](hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus) |
| `config`（`momoji/src/config.rs`） | Layer 3：`AppConfig` 手寫解析／寫出（runtime 容錯＋診斷、strict 供 simulator／tests）；擁有 `kernel::ImePrefs` 值 | 不套用前光、不實作 IME 行為 | [AGENTS.md](../AGENTS.md) |
| `render`（`momoji/src/render/`） | Layer 3：`GrayCanvas` 與互逆座標轉換、髒矩形規劃（`dirty_rect.rs`）、`SwashFontEngine` 字型載入與 `GSUB vert`（`font/`，實作 `TextMeasurer`） | 不做文件排版、不依賴 `config`／`writer`、不發 ioctl、不定義 widget 版面 | [render/mod.rs](../momoji/src/render/mod.rs) |
| `writer`（`momoji/src/writer/`） | Layer 3：文件緩衝（`buffer/`）、段落樹（`paragraph_tree/`）、內聯 Ruby 投影（`inline_text/`）、排版與游標（`layout/`）、視窗收斂（`viewport/`）、字簇／禁則／`TypesetProfile`（`cjk_rules/`）、兩層差分（`diff/`）、草稿／WAL（`drafts/`、`wal/`）與背景存檔 worker（`save_worker.rs`） | 不依賴 `render`／`config`／`ime`／`locale`、不畫像素、不排程存檔；`DocHash`／`byte_len`／`\n` 永不經 `inline_text` | [writer/AGENTS.md](../momoji/src/writer/AGENTS.md) |
| `ime`（`momoji/src/ime/`） | Layer 3：無 UI 日文轉換核心：`controller/`（`JapaneseImeController`）、`mozc_dict`（mmap 辭典與資產驗證）、`viterbi/`、`romaji.rs`、`notes.rs`（註記注入介面）、`user_dict/`（無時鐘學習字頻與存檔快照） | 不擁有 `ImePrefs`／跨層 DTO、不依賴 `lexicon`、不排程存檔、不直接編輯文件 | [ime/AGENTS.md](../momoji/src/ime/AGENTS.md) |
| `lexicon`（`momoji/src/lexicon/`） | Layer 3：獨立唯讀離線詞意／多群組類語／同音短註／注音反查（`model.rs`、`store.rs` `MMLX` v2、`zhuyin/` `MMZY` v1、`homophone/`） | 嚴禁依賴 `ime`（僅經 `app/lexicon_adapter.rs` 注入）、無 UI、無可變全域狀態 | [lexicon/AGENTS.md](../momoji/src/lexicon/AGENTS.md) |
| `ui`（`momoji/src/ui/`） | Layer 4：純唯讀檢視層：`writer_view/`、`overlay_menu/`、`outline_view.rs`、`split_view.rs`、`furigana_overlay.rs`、`lexicon_overlay/`、`zhuyin_overlay/`、`pairing_dialog.rs`、`recovery_dialog.rs`、`sleep_screen.rs`、`primitives.rs`；文案取自 `locale::active` | 不持有狀態、不接受業務型別 `&mut`、不依賴 `ime`／`app`／`config`／硬體層 | [ui/mod.rs](../momoji/src/ui/mod.rs) |
| `app`（`momoji/src/app/`） | Layer 5：唯一編排層：`WriterApp` 與無環子協調器：`workspace/`、`persistence/`、`display/`、`keyboard/`、`keymap.rs`、`ruby_utils.rs`、`menu/`、`lifecycle.rs`、`surfaces/`（單表模態分派 `ActiveModal`）、`lexicon_adapter.rs`、`timers.rs`、`outline.rs`、`diff_mode.rs`、`recovery.rs` | 不定義硬體事實、不直讀 `/proc` 或呼叫 `libc::`、不依賴 `runtime`、不在 `surfaces/` 外硬寫模態優先序、禁止 `keymap`/`keyboard` ↔ `surfaces` 環 | [app/AGENTS.md](../momoji/src/app/AGENTS.md) |
| `runtime`（`momoji/src/runtime/`） | Layer 6：生命週期與執行期編排：機型抽象（`board/`、`board/kobo_clara_bw.rs`）、資產 preflight（`preflight.rs`）、主迴圈（`event_loop.rs`）、休眠／喚醒（`sleep.rs`）、關閉重試與退出碼（`shutdown.rs`）、效能監控（`perf.rs`）、硬體探針（`probe.rs`） | 不處理按鍵語意、不繪製 UI widget、不呼叫 `reboot`／`poweroff` | [runtime/AGENTS.md](../momoji/src/runtime/AGENTS.md) |

非模組入口（不在 `dep_rule()` 管轄內）：

- `momoji/src/main.rs` 與 `momoji/src/lib.rs`：精簡 CLI 分派（`--check-assets`、`--probe-hw`、`--probe-wal`）與 composition root。
- `xtask/`：主機側工具（資產下載、Mozc 辭典建置、驗證門禁、模擬器）；辭典格式契約見 [ime/AGENTS.md](../momoji/src/ime/AGENTS.md)。

## 2. 六條完整呼叫路徑

### 2.1 鍵盤輸入

```text
momoji/src/input/watcher/: spawn_input_watchers（背景執行緒、獨占 grab）
  → momoji/src/input/keyboard.rs: KeyboardStateMachine（linux_keycode_to_ime → KeyCode）
  → InputEvent::KeyStroke 經 mpsc 送主執行緒
  → momoji/src/runtime/event_loop.rs: drain 佇列並以 RefreshMode::merge 合併
  → momoji/src/app/keyboard/: WriterApp::handle_key_stroke_with_hw（無硬體測試入口：handle_key_stroke）
  → momoji/src/app/surfaces/: active_modal() 優先處理焦點彈窗（Pairing > OverlayMenu > Recovery > EditorOverlay）
  → momoji/src/app/keymap.rs: resolve_key 分派為 Command／DirectEdit／RouteToIme
  → RouteToIme：momoji/src/app/keyboard/ime_bridge.rs: route_through_ime → kernel::ImeEngine::handle_key（ime/controller/）
     outcome 由 app 套用至 buffer（ime 不直接編輯文件）
  → momoji/src/writer/buffer/ 編輯（游標／刪除一律經 writer/cjk_rules/ 字簇邊界）
  → 回傳 RefreshMode → runtime/event_loop.rs 合併後呼叫 render_and_flush（見 2.3）
```

熱插拔支線：`momoji/src/input/watcher/` 發出 `InputEvent::KeyboardLifecycleChanged` → `momoji/src/app/keyboard/mod.rs: handle_keyboard_lifecycle_changed`（見 [input/AGENTS.md](../momoji/src/input/AGENTS.md)）。

### 2.2 藍牙連線

```text
啟動：momoji/src/runtime/mod.rs: schedule_startup_bluetooth（已有 uhid 鍵盤則沿用，否則 AutoReconnect）
配對／操作：app → momoji/src/bluetooth/service/: BluetoothService::send(BtCommand)（背景 worker）
  → momoji/src/bluetooth/mtk/ 後端
  → BtEvent 經 mpsc 回傳 → momoji/src/app/timers.rs: tick_timers 輪詢 poll_events() 處理
  → momoji/src/ui/pairing_dialog.rs 渲染配對提示（DTO 定義於 momoji/src/kernel/bluetooth.rs）
就緒判準：D-Bus Connected ＋ input 模組確認對應的 uhid/evdev 節點存在（見硬體 SSOT §2）
```

### 2.3 畫面更新

```text
app 各 handler 回傳 RefreshMode → runtime/event_loop.rs: RefreshMode::merge 合併為單次刷新
  → momoji/src/app/display/scene.rs: render_and_flush
  → momoji/src/app/display/frame_prep.rs: prepare_pane_window（writer/viewport/）＋ prepare_pane_diff_marks
  → momoji/src/ui/ render_*（writer_view 回傳唯讀輸出與候選列幾何）
  → momoji/src/app/display/overlays.rs: render_overlays_and_flush → surfaces/ render_active_modals（焦點優先序反序）
  → momoji/src/render/canvas.rs: GrayCanvas 繪製 → project_to_native（邏輯 → 原生唯一變換）
  → momoji/src/display/mod.rs: draw_gray（局部更新經 render/dirty_rect.rs: plan_dirty_rects）
  → momoji/src/display/fbdev/linux.rs 寫入 framebuffer ＋ momoji/src/display/hwtcon.rs ioctl（僅配對 modal 後 wait_for_complete）
```

### 2.4 存檔

```text
編輯標髒 → momoji/src/app/timers.rs: tick_timers → momoji/src/app/persistence/scheduler.rs: tick_autosave
  → 背景路徑：聚合到期項目組成單一 job 送 momoji/src/writer/save_worker.rs → momoji/src/writer/drafts/mod.rs: write_snapshot_to_disk
  → 同步路徑：momoji/src/app/persistence/flush.rs: flush_all_dirty（先 drain 在途工作，再逐稿 save_snapshot；設定經 save_file、IME 學習經 momoji/src/ime/user_dict/）
  → momoji/src/sys_util/atomic.rs: write_atomic_* ／ sync_dir
```

### 2.5 睡眠／喚醒

```text
input 送出 InputEvent::PowerKey → runtime/event_loop.rs 檢查喚醒冷卻 → runtime/sleep.rs: run_sleep_cycle
  → teardown_transient_modes(TeardownReason::Sleep) → flush_and_save_draft_result（失敗即中止休眠、留在前景警告）
  → momoji/src/hardware/frontlight.rs: KoboHardware::suspend_frontlight 保存並關閉前光
  → app::render_sleep_screen → display draw_gray（Gc16）＋ wait_for_complete
  → momoji/src/bluetooth/service/: prepare_suspend → sync_filesystem → momoji/src/hardware/power.rs: suspend_to_ram()
     失敗時留在 runtime/sleep.rs 軟休眠重試迴圈
喚醒後：丟棄殘留輸入 → 重新探測鍵盤 → 檢查低電量退出條件（成立則直接退出，不還原前光）
  → resume_frontlight → bluetooth/service/: notify_wake(evdev_connected) → render_and_flush(ForceFull)
```

### 2.6 必要資產 preflight／Nickel 接管

```text
NickelMenu: Momoji / Momoji Debug
  → cmd_output 執行 momoji/scripts/start_momoji.sh --check-assets
  → momoji/src/runtime/preflight.rs 在開啟 fbdev／輸入／D-Bus 前呼叫 validate_required_assets
     → render/font/: SwashFontEngine::load_from_dir_strict（三份必要字型）
     → ime/mozc_dict.rs: validate_required_assets（辭典與接續矩陣）
  → 失敗：--show-asset-help 由 Nickel 顯示部署與備份提示；不停 Nickel、不重開機
  → 成功：cmd_spawn 啟動 launcher → 內層再次 preflight → 關 Wi-Fi、停止 Nickel → main.rs strict loaders 啟動
```

`--allow-empty-assets` 僅供開發用 host 模擬器／測試，不是 Kobo 正式啟動流程。

## 3. 修改需求 → 從哪個檔案開始

| 需求 | 起始檔案 | 備註 |
| :--- | :--- | :--- |
| 新增／修改快捷鍵與按鍵分派 | `momoji/src/app/keyboard/`、`momoji/src/app/keymap.rs` | 先看 `handle_key_stroke` 與 `resolve_key` 分派順序 |
| 新增焦點彈窗／對話框 | `momoji/src/app/surfaces/`、`momoji/src/ui/` | 新增 `ActiveModal` 變體後由編譯器強制補齊所有分派點 |
| 觸控點選、選單互動回應 | `momoji/src/app/menu/`、`momoji/src/app/surfaces/` | 命中區域定義於對應 `ui/` layout 函式 |
| IME 轉換、romaji、學習字頻 | `momoji/src/ime/controller/`、`momoji/src/ime/viterbi/`、`momoji/src/ime/romaji.rs`、`momoji/src/ime/user_dict/`、`momoji/src/ime/notes.rs` | 偏好走 `WriterApp::update_config`；同音短註經 `app/lexicon_adapter.rs` 注入 |
| 振假名（Ruby）排版、編輯彈窗、自動ルビ | `momoji/src/writer/inline_text/`、`momoji/src/writer/layout/annotation.rs`、`momoji/src/app/keyboard/auto_ruby.rs`、`momoji/src/app/surfaces/furigana_edit.rs`、`momoji/src/ui/furigana_overlay.rs` | `DocHash`／`byte_len`／`\n` 永不經 `inline_text`；`editor_overlay.rs` 隔離 `ImeTarget`，`lifecycle.rs` 統一收尾 |
| 離線詞意／類語／同音短註與注音反查彈窗 | `momoji/src/lexicon/`、`momoji/src/app/surfaces/{lexicon,zhuyin}_overlay/`、`momoji/src/ui/{lexicon,zhuyin}_overlay/`、`momoji/src/app/lexicon_adapter.rs` | 與 `ime` 雙向隔離；`MMLX` v2／`MMZY` v1 選填，用 `xtask compile-{lexicon,zhuyin}` 建置 |
| Mozc 二進位格式、辭典建置 | `xtask/src/main.rs`＋`momoji/src/ime/mozc_dict.rs` | 改格式須升版；缺檔／不相容由 preflight 擋下 |
| 直排／橫排版式、禁則、原稿用紙換算 | `momoji/src/writer/cjk_rules/`、`momoji/src/writer/inline_text/`、`momoji/src/writer/layout/` | 量測經 `TextMeasurer`，勿讓 `writer` 依賴 `render` |
| 游標移動、刪除、選取的字簇邊界 | `momoji/src/writer/cjk_rules/`、`momoji/src/writer/layout/cursor.rs` | 禁以 `.chars()`／位元組偏移切割 |
| 大綱／分割／差分模式（行為／檢視） | `momoji/src/app/workspace/`、`momoji/src/app/outline.rs`、`momoji/src/app/diff_mode.rs` | 檢視在 `ui/outline_view.rs`、`ui/split_view.rs`、`ui/writer_view/diff_marks.rs` |
| 畫面外觀、選單版面、對話框 | `momoji/src/ui/` | 只改檢視不改狀態 |
| 字型載入、字重、直排 `GSUB vert` | `momoji/src/render/font/` | 相關 real-asset 測試見 [ime/AGENTS.md](../momoji/src/ime/AGENTS.md) |
| 螢幕旋轉、座標換算 | `momoji/src/render/canvas.rs` | `project_to_native` 與 `native_touch_to_logical` 必須互逆 |
| 刷新波形選擇、髒矩形規劃 | `momoji/src/app/display/`、`momoji/src/render/dirty_rect.rs`、`momoji/src/display/mod.rs` | 優先序在 `app/mod.rs` 的 `RefreshMode::merge` |
| fbdev／hwtcon ioctl、UAPI 結構 | `momoji/src/display/hwtcon.rs`、`momoji/src/display/fbdev/` | 保留 32/64 位元斷言 |
| 藍牙配對、重連、搜尋列表 | `momoji/src/bluetooth/service/`、`momoji/src/bluetooth/reconnect.rs`、`momoji/src/bluetooth/mtk/` | 遵守 [bluetooth/AGENTS.md](../momoji/src/bluetooth/AGENTS.md) |
| evdev 讀取、熱插拔、觸控校正 | `momoji/src/input/watcher/`、`momoji/src/input/discovery.rs`、`momoji/src/input/sysfs.rs`、`momoji/src/input/touch.rs` | 事件統一經 `InputEvent` |
| 前光參數、電池遙測、suspend 底層 | `momoji/src/hardware/` | 安全上限見硬體 SSOT §4 |
| 存檔、復舊、WAL、原子寫入 | `momoji/src/app/persistence/`、`momoji/src/writer/drafts/mod.rs`、`momoji/src/writer/wal/`、`momoji/src/sys_util/atomic.rs` | 直接寫入受 `repo_hygiene` 白名單管制，見 [writer/AGENTS.md](../momoji/src/writer/AGENTS.md) |
| 新增設定項目 | `momoji/src/config.rs` | IME 偏好型別在 `kernel`，值存於 `AppConfig.ime` |
| 主迴圈節奏、退出碼、效能監控 | `momoji/src/runtime/`、`momoji/src/app/timers.rs` | 睡眠在 `runtime/sleep.rs`；perf 在 `runtime/perf.rs` |
| 測試與架構護欄 | `momoji/tests/`、`momoji/tests/arch_deps.rs`、`momoji/tests/repo_hygiene/` | 單元測試同置於模組 `tests.rs`／`tests/` |
| 環境變數、資產 preflight、探針 | `momoji/src/runtime/preflight.rs`、`momoji/src/runtime/probe.rs`、`momoji/src/sys_util/env.rs` | 介面見 [environment.md](environment.md) |
| 打包、launcher、CI、驗證、模擬器 | `.github/workflows/build-kobo.yml`、`momoji/scripts/`、`xtask/src/verify.rs`、`xtask/src/sim/` | 驗證權威定義見 `xtask/src/verify.rs` header |
| USB RNDIS 開發模式（dev-only） | `tools/rndis/usb_rndis.sh`、`tools/rndis/nm_rndis_config` | 不進 release bundle |

## 4. SSOT 索引

| 主題 | 權威來源（SSOT） |
| :--- | :--- |
| 實測硬體／OS 事實（N365） | [docs/hardware/kobo-clara-bw.md](hardware/kobo-clara-bw.md) |
| 模組依賴邊界 DAG | [momoji/tests/arch_deps.rs](../momoji/tests/arch_deps.rs) 的 `dep_rule()` |
| 長期架構與倉庫衛生護欄 | [momoji/tests/repo_hygiene/](../momoji/tests/repo_hygiene/main.rs) |
| 產品、品質與模組守則 | [AGENTS.md](../AGENTS.md) 與各子模組 `AGENTS.md` |
| 驗證分層與資產／覆蓋率政策 | [`xtask/src/verify.rs`](../xtask/src/verify.rs) 開頭 header |
| 環境變數介面 | [docs/environment.md](environment.md) 與 `momoji/src/sys_util/env.rs` |
| 跨層純值型別與核心 Trait | `momoji/src/kernel/` |
| 資產 Manifest 與魔數常數 | `momoji/src/assets/mod.rs` |
| 編譯期 UI 文案單一切換點 | `momoji/src/locale/mod.rs`（`locale/ja/`） |
| 原子寫入與目錄同步 | `momoji/src/sys_util/atomic.rs` |
| 字簇邊界、禁則與排版量測常數 | `momoji/src/writer/cjk_rules/` |
| 設定值擁有者 | `momoji/src/config.rs`（`AppConfig`） |
| Mozc 二進位格式與 POS ID 契約 | `momoji/src/ime/mozc_dict.rs`、`momoji/src/ime/user_dict/`（見 [ime/AGENTS.md](../momoji/src/ime/AGENTS.md)） |
| 離線辭典／注音反查格式（`MMLX` v2／`MMZY` v1） | `momoji/src/lexicon/{store.rs,zhuyin/store.rs}`、`momoji/src/assets/mod.rs`（見 [lexicon/AGENTS.md](../momoji/src/lexicon/AGENTS.md)） |
| ioctl、UAPI 結構與波形常數 | `momoji/src/display/hwtcon.rs`、`momoji/src/display/fbdev/mod.rs` |
| 輸入裝置探測基準常數 | `momoji/src/input/sysfs.rs`、`momoji/src/input/discovery.rs`、`momoji/src/input/mod.rs` |
| 雙軌 D-Bus 與 MTK Bluedroid 守則 | [momoji/src/bluetooth/AGENTS.md](../momoji/src/bluetooth/AGENTS.md) |

### 4.1 Fork 擴充指引（新增機型 / 新增語言）

| 擴充維度 | 需實作或替換的檔案／接縫 | 不需改動的核心 |
| :--- | :--- | :--- |
| 新增硬體機型（Board） | 新增 `momoji/src/runtime/board/` 機型模組（實作 `RuntimePlatform`、`DeviceCapabilities`、`RuntimeTimings` 與資料夾／日誌策略）；依硬體實作 `DisplayBackend`（`momoji/src/display/`）、`HardwareBackend`（`momoji/src/hardware/`）、`HidProbe`／輸入監聽（`momoji/src/input/`）、`BluetoothBackend`（`momoji/src/bluetooth/`，無藍牙或內建鍵盤用 `NullBluetoothBackend`）；於 `momoji/src/main.rs` 接線新機型 | `kernel`、`locale`、`writer`、`ime`、`lexicon`、`ui`、`app`、`runtime/{event_loop,sleep,shutdown,preflight,probe}.rs` |
| 新增語言（Locale / IME） | 新增 `momoji/src/locale/` 語系模組（與 `momoji/src/locale/ja/` 同介面）並切換 `momoji/src/locale/mod.rs` 的 `pub use ... as active;`；依需要提供 `kernel::ImeEngine` 實作（`momoji/src/ime/`）與對應 `TypesetProfile`（`momoji/src/writer/cjk_rules/profile.rs`）；若字型／辭典檔不同，同步更新 `momoji/src/assets/mod.rs` 與 `momoji/src/render/font/` `LangSysTag` | `sys_util`、`display`、`hardware`、`input`、`bluetooth`、`runtime/board/`、`ui` 版面與 `app` 協調流程 |

## 5. 建置與驗證指令

> 驗證分層與回報規則的權威定義在 [`xtask/src/verify.rs`](../xtask/src/verify.rs) 開頭 header；本節只是速查表。

| 指令 | 涵蓋範圍 | 資產缺失時 |
| :--- | :--- | :--- |
| `cargo xtask verify`（預設 `--fast`） | fmt、host／cross-target Clippy、`arch_deps`／`repo_hygiene`、tree ban | 不使用資產；不跑其餘測試或模擬器 |
| `cargo test --workspace` | workspace tests（real assets 預設必要） | 缺資產即失敗 |
| `MOMOJI_REQUIRE_REAL_ASSETS=0 cargo test --workspace` | partial workspace tests（不得回報為完整覆蓋） | real-asset tests 可跳過 |
| `MOMOJI_REQUIRE_REAL_ASSETS=1 cargo test --workspace` | 完整 real-asset workspace tests（同預設） | 缺資產即失敗 |
| `cargo xtask verify --host`／`--ci` | `--fast` ＋ real-assets 測試、`test_pack_for_llm.py`、模擬器 | 缺資產即失敗 |

- 最終測試／交付（含雲端 AI）：先 `prepare-assets` 再 `cargo xtask verify --host`；硬體變更另依[實機驗收矩陣](hardware/kobo-clara-bw-acceptance-matrix.md)驗收。完整分層、CI 與資產旗標規則見 [`xtask/src/verify.rs`](../xtask/src/verify.rs) header 與 [environment.md](environment.md)（CI 設定在 [`.github/workflows/build-kobo.yml`](../.github/workflows/build-kobo.yml)）。
- ARMv7 正式建置固定 `-C target-cpu=cortex-a53`（[`.cargo/config.toml`](../.cargo/config.toml)，唯一實測機型 N365 = MT8110），產出不可在 generic ARMv7 執行。
- 裝置診斷：`momoji --probe-hw`、`momoji --check-assets`（皆唯讀、不停 Nickel）；LLM context 打包：`python3 pack_for_llm.py`。

```bash
# 字型＋Mozc 辭典資產（需網路＋curl）
cargo run --release -p xtask -- prepare-assets
cargo run --release -p xtask -- prepare-assets --out-dir dist/.adds/momoji/assets
cargo run -p xtask -- prepare-fonts [--out-dir <dir>]
cargo run -p xtask -- compile-mozc  [--out-dir <dir>] [--cache-dir <dir>]
# 測試與模擬器（輸出至 target/sim-output；--host/--ci 比對 tests/replay/golden-manifest.txt）
MOMOJI_REQUIRE_REAL_ASSETS=1 cargo test --workspace
MOMOJI_REQUIRE_REAL_ASSETS=0 cargo test --workspace   # partial tests
cargo xtask sim
cargo xtask sim --list
cargo xtask sim --scenario 02_ime
cargo xtask sim --allow-empty-assets --no-png   # 僅開發用 asset-free 模式
cargo xtask sim --update-golden   # 人工審核差異後才可重生
# IME Open-Set 離線量化盲測（輸出至 target/ime-eval/）
python3 tools/ime_eval/fetch_aozora_corpus.py --out target/ime-eval/aozora_open_set.tsv --total 600 --audit 200 --seed 20261222
cargo run --release -p xtask -- ime-eval --corpus target/ime-eval/aozora_open_set.tsv --report target/ime-eval/report.md --errors target/ime-eval/error_cases.tsv
# Kobo ARMv7 交叉建置
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=arm-linux-musleabihf-gcc \
  cargo build --release -p momoji --target armv7-unknown-linux-musleabihf
```

## 維護規則

- **何時更新**：僅在結構變更時同步更新（新增／移除頂層模組或主要子系統、§2 呼叫鏈增刪、§3 任務起始檔異動、§4 SSOT 搬移／更名、§5 驗證入口變更）。
- **不要寫進來**：個別新增 struct／helper、可見度重構、遷移紀錄、常數數值或依賴白名單；這些細節應留在模組 `//!` 頭、子模組 `AGENTS.md` 或對應 SSOT。
- **大小上限**：24 KiB（`DEVELOPER_MAP_MAX_BYTES = 24 * 1024`，位於 `momoji/tests/repo_hygiene/docs_scripts.rs`）。
