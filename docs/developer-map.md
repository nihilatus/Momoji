# Developer Map — Momoji 模組地圖

> 本文件是非權威索引，不是 SSOT；與 SSOT／程式碼衝突時以其為準。只寫符號名與檔案路徑，不寫行號與數值。

## 1. 每個模組負責什麼、不負責什麼

頂層 16 模組定義於 `momoji/src/lib.rs`（單向 7 層（Layer 0–Layer 6）DAG：Layer 0 `kernel` → Layer 1 `sys_util` / `assets` / `locale` → Layer 2 `display` / `hardware` / `input` / `bluetooth` → Layer 3 `config` / `render` / `writer` / `ime` / `lexicon` → Layer 4 `ui` → Layer 5 `app` → Layer 6 `runtime`）；邊界依 `dep_rule()`（SSOT），本文件不重抄。每個模組根的 `//!` 契約頭亦直接標明 `Layer | 唯一職責 | 禁止事項 | 擴充接縫`。

| 模組 | 負責 | 不負責（邊界） | 先讀 |
| :--- | :--- | :--- | :--- |
| `kernel`（`momoji/src/kernel/`） | Layer 0 純領域型別與核心 Trait：`ScreenOrientation`、`RectF`、`device.rs`（`DeviceCapabilities` 含 `device_name`）、`WritingDirection`、`WriterFontFamily`（不含檔名）、字級／字重／書寫方向／字型／螢幕方向／焦點模式／自動振假名共用預設常數與 helper、`PhysicalKeyboardLayout`、`SpaceWidthMode`、`VerticalImeArrowMode`、`KeyCode`、`HardwareKeyStroke`、`ime.rs` 純 IME 介面與 DTO／偏好（`ImeEngine`、`ImePrefs` 含 `native_mode`、`ImePhase`、`InlineClauseSpan`、`ImeCandidate`、`ImeRenderState`、`ImeKeyOutcome`、`CommittedMorpheme`／`CommittedClause`（`reading`）、`CommittedConversion`、`LearningSaveSnapshot::Ready { revision, files }`）、`TextMeasurer`、`SysfsKeyboardNode`、`HidProbe`（`has_external_keyboard`／`external_keyboard_nodes`）／`NoopHidProbe`、`BtDeviceRow`／`BtStatusKind`／`BtErrorKind`／`BtNoticeKind`／`PairingPrompt`／`PairingPromptKind`／`PairingSummaryKind` | 零內部模組依賴、零 I/O、零可變全域狀態、零 UI 文案 | [kernel/mod.rs](../momoji/src/kernel/mod.rs)、[AGENTS.md](../AGENTS.md) |
| `assets`（`momoji/src/assets/mod.rs`） | Layer 1 純宣告式 Manifest：`AssetId`（含 `ALL`）、`AssetSpec`、子目錄與魔數常數（`KDMD`/`KDCN`/`MMLX`）、`font_file_name`、`path_under_base`／`path_under_assets`（`LexiconDict` 為選填 `required: false`） | 不呼叫任何上層領域引擎、不做檔案驗證或載入（由 `runtime/preflight.rs` 窮舉呼叫 strict loader） | [assets/mod.rs](../momoji/src/assets/mod.rs)、[AGENTS.md](../AGENTS.md) |
| `locale`（`momoji/src/locale/`） | Layer 1 編譯期靜態 UI 文案表：`pub mod ja; pub use ja as active;`（單一語系切換點），依領域切分為 `ja/{labels,bt,menu,notices,ui}.rs`（純 `&'static str` 常數與純格式化函式，含 `format_genko_sheets`、`UNTITLED_HEADING`、`ime_mode_badge`、參數化 `device_name` 之 `format_returning_to_home`／`format_menu_exit_default`／`pairing_dialog_instructions`／`bt_error_text`／`bt_notice_text`，不含硬編碼裝置名） | 零 I/O、零可變全域狀態、零外部 crate、僅依賴 `kernel`；禁止 `kernel`／`sys_util`／`assets`／Layer 2–3 依賴本模組（僅 `ui`／`app`／`runtime` 可匯入） | [locale/mod.rs](../momoji/src/locale/mod.rs)、[AGENTS.md](../AGENTS.md) |
| `sys_util`（`momoji/src/sys_util/`） | 原子寫入（`atomic.rs`）、`env.rs` registry／解析、`lru.rs`、`mmap.rs`（`ByteBacking`）、`perf.rs` 格式化、`time.rs` 時區診斷／核心時區同步（`sync_kernel_timezone_to_localtime`） | 不做領域策略、不持有狀態、不產生 UI 文案 | [environment.md](environment.md) |
| `display` | `/dev/fb0` 與 MTK `hwtcon`：`EinkDisplay::draw_gray`、`Waveform`、`DisplayError`、UAPI 結構與 ioctl | 不排版面、不量字、不管前光；只接收已投影的原生像素 | [display/AGENTS.md](../momoji/src/display/AGENTS.md)、[硬體 SSOT §4](hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) |
| `ime` | 無 UI、無硬體的日文轉換核心：`controller/`（`JapaneseImeController` 實作 `kernel::ImeEngine`，並集中持有按鍵分類單一判定與 `pub(in crate::ime) kkc_engine`）、Mozc mmap 辭典（`mozc_dict`：`KkcDictionary`、`load_dictionary`、`validate_required_assets`）與 Viterbi 轉換（`pub(in crate::ime)` 內部欄位＋`dictionary()` 存取、`KkcCandidate` 為 `kernel::ImeCandidate` 別名）、`notes.rs`（`CandidateNoteProvider`／`NoopNoteProvider` 注入介面）、`user_dict/`（使用者辭典、無時鐘學習字頻、`snapshot_learning_for_save` 產生有序 `files` 與 `MOZC_USER_DICT_POS_CHECKS`／`MOZC_USER_DICT_MAX_POS_ID` SSOT）；除 `mozc_dict` 與 `user_dict` 外其餘子模組均收斂為 `pub(crate)` | 不定義或擁有 `ImePrefs`／`ImeEngine`／跨層 IME DTO（型別在 `kernel`，偏好值由 `AppConfig.ime` 擁有）、`user_dict/` 不讀 `Instant`、不依賴 `lexicon`（靜態同音短註已遷出）、不排程存檔、不畫候選字列、不解 evdev 碼、不直接編輯文件 | [ime/AGENTS.md](../momoji/src/ime/AGENTS.md) |
| `lexicon`（`momoji/src/lexicon/`） | Layer 3 獨立唯讀離線詞意／同義詞模組：`model.rs`（`LexiconEntry`、`SynonymGroup`、`LexiconQuery`、`StaticHomophoneLexicon`、`NoopLexicon`、`CompositeLexicon` 含 `with_fallback`）、`store.rs`（`MMLX` v1 `ByteBacking` mmap 唯讀引擎與 `open_optional`）、`homophone/`（靜態同音字短註表與活用比對） | 嚴禁依賴 `ime`（僅透過 `app/lexicon_adapter.rs` 注入 `ime::CandidateNoteProvider`）、無 UI、無可變全域狀態 | [lexicon/AGENTS.md](../momoji/src/lexicon/AGENTS.md) |
| `hardware`（`momoji/src/hardware/`） | `KoboHardware`／`HardwareBackend`（`suspend_frontlight()`／`resume_frontlight()` 不暴露 `FrontlightSnapshot`，快照由 `KoboHardware` 私有持有）：前光（`frontlight.rs`、`lm3630a.rs`）、偵測（`detect.rs`）、`DeviceState`（含 `is_low_battery_exit_below`）／`BatteryTelemetry` 讀取、`power.rs`（`suspend_to_ram()`） | 不碰 framebuffer、不決定退出時機（`runtime` 讀狀態後決策） | [硬體 SSOT §4](hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend) |
| `config` | `AppConfig`：`momoji.conf` 手寫解析（runtime `load_file`＋diagnostics、strict `load_file_strict`、`save_file`；同時接受 `japanese_mode`／`native_mode`，寫出維持 `japanese_mode`）、引用 `kernel` 共用預設常數、`auto_ruby_mode`、擁有 `kernel::ImePrefs` 值 | 不套用前光（呼叫端向 `hardware` 寫）、不實作 IME 行為；runtime 容錯但 simulator fixtures 嚴格失敗 | — |
| `input` | 背景執行緒讀 evdev：`spawn_input_watchers`、`InputEvent` 協定、觸控校正、sysfs 裝置探測與 `SysfsHidProbe`（以 `uhid` 探測實作 `kernel::HidProbe`）、Linux keycode → `kernel::KeyCode`（`linux_keycode_to_ime`）、電源鍵 | 不配對藍牙（`bluetooth` 僅透過注入的 `kernel::HidProbe` 查詢，不再直接依賴本模組）、不詮釋快捷鍵語意、不支援 USB OTG（明確非目標） | [input/AGENTS.md](../momoji/src/input/AGENTS.md)、[硬體 SSOT §3](hardware/kobo-clara-bw.md#3-input--evdev--virtual-input-nodes) |
| `render` | 邏輯畫布 `GrayCanvas`、互逆座標變換（`project_to_native`／`native_touch_to_logical`）、`plan_dirty_rects` 髒矩形規劃、`SwashFontEngine` 字型載入與描畫（含 `load_from_dir_with_lang`／`load_from_dir_strict_with_lang`、`set_vertical_gsub_lang_tag` 重解析並清空 `glyph_cache` 與 `gsub.rs` Pan-CJK `ScriptList` `LangSysTag` 支援 `parse_with_lang`／`parse_bytes_with_lang`；直接實作 `kernel::TextMeasurer`） | 不做文件排版、不依賴 `config` 或 `writer`、不發 ioctl、不定義 widget 版面 | — |
| `bluetooth` | `BluetoothService`（含無 worker 的 `disabled()`）背景 worker 與 `BtCommand`／`BtEvent` 協定、`NullBluetoothBackend`（無藍牙／內建鍵盤裝置用）、MTK Bluedroid 後端（雙軌 D-Bus，細節見子模組 `AGENTS.md`）、重連狀態機、鍵盤配對判別；對外狀態／錯誤／通知一律以 `kernel` 型別列舉傳遞（內部 `mtk/` `Display` 保留未截斷 raw D-Bus `stderr`） | 不直接依賴 `input`（透過注入之 `kernel::HidProbe` 探測 live 外部鍵盤節點）、不畫配對對話框、不依賴 `locale`、不產生 UI 文案（共享 DTO／列舉在 `kernel/bluetooth.rs`）、不碰 app 狀態、不用標準 BlueZ 假設 | [bluetooth/AGENTS.md](../momoji/src/bluetooth/AGENTS.md)、[硬體 SSOT §2](hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus) |
| `writer` | 文件模型與持久化核心：`WriterDocumentBuffer`（`buffer/`：`mod`/`history`/`edit`/`section`，承接 `TypesetProfile`）、段落樹（`paragraph_tree/`：`mod`/`hash`/`node`/`snapshot`/`snapshot_diff`/`stream`/`tree`，定義 `TreeParaIdx`；無標題時 `OutlineEntry::title` 留空）、單段內聯投影層（`inline_text/`：`mod`/`model`/`codec`/`edit`，嚴格 `｜base《reading》` codec 與 `PlannedParagraphEdit`，生產預設 `ExplicitRuby`）、排版與游標移動（`layout/`：`model`/`annotation`/`vertical`/`horizontal`/`index`/`index_edit`/`cache`/`cursor`，`LayoutKey::policy` 傳遞 `TypesetPolicy`，定義 `LayoutParaIdx`）、視窗收斂與共用幾何（`viewport/`：關聯欄位私有化之 `WriterViewport`、`WriterTypography` 含 `TypesetProfile`、`BodyInsets`／`BodyGeometry` 讀取 `profile.metrics` 與 `profile.policy`、`vertical_col_center_x_with_metrics`／`horizontal_line_baseline_y_with_metrics`、`TransientOverlay`、`prepare_visible_window`，直接消費 `kernel::InlineClauseSpan`）、字簇與禁則（`cjk_rules/`：`mod`/`roles`/`grapheme`/`word`/`metrics`/`profile` 含 `TypesetProfile::genko_cells_per_sheet`、`TYPESET_PROFILE_JA`、`TYPESET_PROFILE_ZH_TW`、`vertical_glyph_offset_for_profile`）、兩層差分（`diff/`：`mod`/`tree`/`inline`/`cache`/`nav`，`DiffHunk` 與導覽使用 `TreeParaIdx`，無 `thread_local!`）、`DraftRepository` 與 WAL（`wal/`：`mod`/`format`/`storage`/`replay`/`probe`）／復舊候選、背景存檔 worker（依序寫出 `LearningSavePart::files`） | 不依賴 `render`／`config`／`ime`／`locale`（共用型別、`InlineClauseSpan` 與 `TextMeasurer` 在 `kernel`；原稿用紙文案格式化與預設無題文案在 `locale`；`DocHash`／`byte_len`／`\n` 永遠對應 raw bytes，不經 `inline_text`；全區無 `thread_local!` 或可變全域狀態）、不描像素、不發顯示更新、不排程何時存檔（`app` 負責） | [writer/AGENTS.md](../momoji/src/writer/AGENTS.md) |
| `ui` | 純唯讀檢視層（UI 文案取自 `locale::active`）：`writer_view`（`render_writer_body`／`render_writer_screen` 僅收不可變 `PreparedPaneFrame`／`PreparedScreenFrame` 與以 `LayoutParaIdx` 索引的唯讀 `PreparedDiffMarks` 並回傳 `BodyRenderOutput`，直排字形偏移依 `WriterTypography::profile` 呼叫 `vertical_glyph_offset_for_profile`、橫排行距讀取 `profile.metrics`、狀態列讀取 `profile.genko_cells_per_sheet()`）、`overlay_menu` 各分頁（`MenuTab::visible_tabs`／`label`、`compute_menu_layout_for` 依 `has_bluetooth` 隱藏藍牙分頁、`genko_cells_per_sheet` 與 `device_name` 驅動文案）、`furigana_overlay`（純借用 ViewModel 振假名編輯卡、即時預覽與 `hit_test`）、`lexicon_overlay`（純借用 ViewModel 離線字典卡片與 `hit_test`）、`primitives`（共用的 E-Ink 按鈕與寬度截斷繪製輔助）、大綱（空標題顯示 `locale::active::UNTITLED_HEADING`）／分割／差分、配對（傳入 `device_name`）與復舊對話框（`render_recovery_dialog_with_sheet_cells`）、休眠畫面（`sleep_screen.rs::sleep_orientation_for` 依原生長寬比決定朝向） | 不持有狀態、無可變全域狀態、不接受 `&mut` 業務／快取／視窗參數、不依賴 `ime`／`app`／`display`／`hardware`／`input`／`bluetooth`／`assets`／`config`（IME DTO 與 BT 顯示列舉一律自 `kernel` 匯入）、不存檔 | — |
| `app` | 唯一編排層：`WriterApp`（零 `pub` 欄位，`WriterAppDeps` 注入 `Box<dyn ImeEngine>` 與共用 `Arc<CompositeLexicon>`，持有 `TypesetProfile`（`set_typeset_profile` 同步更新 `SwashFontEngine::set_vertical_gsub_lang_tag`）與 `set_device_capabilities` 接線之 `has_bluetooth`／`device_name`，對外經 `ime`/`ime_mut`、`drafts`/`drafts_mut`、`bt`/`bt_mut` 存取；`CommitImeOptions`／`AutoRubyCommitPolicy` 集中於 `app/mod.rs`；使用者通知文案透過 `locale::active` 格式化）與無環子協調器：`workspace/`（防分裂腦 `DocumentState`/關聯欄位私有化之 `PaneState`/`Workspace`）、`persistence/`（排程／完成／強制沖刷，並以 `app.now()` 統一持有 `learning_dirty_since`）、`display/`（場景組裝／刷新／`frame_prep.rs`／`overlays.rs`）、`keyboard/`（分派／指令／直接編輯／IME 橋接與 `ImeTarget` 隔離／出版慣例對齊 `auto_ruby.rs`）、`keymap.rs`（純路由葉模組，零 `surfaces`／`WriterApp` 依賴，依 `ruby_features_enabled` 與 `ImeEngine` 預先分類之 `EditorKeyCaps` 路由，不含模態專屬指令）、`ruby_utils.rs`（無環葉模組，集中 Ruby 長度上限與清洗 helper）、`menu/`（非模態觸控／選單動作，依 `has_bluetooth` 守衛藍牙分頁與徽章）、`lifecycle.rs`（統一 `teardown_transient_modes`／`TeardownReason`）、`surfaces/`（單表靜態分派 `ActiveModal`／`define_modals!` 並持有 `input_context`／`editor_key_caps`：`pairing`、`overlay_menu`、`recovery` 各自解析與執行模態按鍵，`editor_overlay` 含 `EditorOverlay`／`OverlayBindingToken`／衍生 `ImeTarget`，`furigana_edit` 含轉換中單次自動ルビ、`Idle` `Ctrl+J` 漢字自動選取／隔離 `RubyField` IME 與原子 Ruby 提交與解除，`lexicon_overlay` 含 `Ctrl+T` 辭典導向最長比對／導覽／原子置換）、`lexicon_adapter.rs`（接線共用 `Arc<CompositeLexicon>` → `ime`）、`timers.rs`、`outline.rs`、`diff_mode.rs`、`recovery.rs` | 不定義硬體事實、不直讀 `/proc` 或呼叫 `libc::`（非測試程式碼；效能監控在 `runtime/perf.rs`）、不鏡像特定語言 IME 鍵位、不實作轉換演算法與 buffer 內部、不描繪 widget、不依賴 `runtime`、不在 `surfaces/` 外硬寫模態優先序、禁止 `keymap <-> surfaces` 與 `keyboard <-> surfaces` 雙向環 | [app/AGENTS.md](../momoji/src/app/AGENTS.md) |
| `runtime`（`momoji/src/runtime/`） | Layer 6 生命週期與執行期編排：公開泛用主幹 API（`RuntimePlatform`、`RuntimeTimings`、`run_event_loop_with`、`run_sleep_cycle_with`、`run_shutdown_with`、`schedule_startup_bluetooth_if_enabled`）、`board/`（轉匯出 `kernel::DeviceCapabilities` 與單一機型模組 `board/kobo_clara_bw.rs`：集中 `KoboRuntimePlatform`、`KOBO_CAPABILITIES`、`KOBO_DEFAULT_BASE_DIR`、`KOBO_RUNTIME_TIMINGS`、`/tmp/momoji.log` `trim_tmp_log_if_needed`、FAT32 核心時區同步、MTK `bt_suspend_ack_timeout` 與硬體／顯示／藍牙／輸入組裝 helper）、`perf.rs`（原 `app/perf.rs`，含 `PerfIdleMonitor` 與 frame perf 記錄）、`preflight.rs`（資產窮舉驗證，字型委派 `SwashFontEngine`、IME 資產委派 `ime::validate_required_assets`／`ime::load_dictionary`，不直接依賴 `MozcMmapDictionary`；含 base-dir policy）、`event_loop.rs`（主迴圈／`RefreshMode::merge`／依 `low_battery_exit_pct` 輪詢電量）、`sleep.rs`（休眠／喚醒與軟休眠重試；依 `has_bluetooth`／`low_battery_exit_pct` 守衛，提示文案取自 `locale::active`）、`shutdown.rs`（存檔重試、依 `has_bluetooth` 守衛 BT 關閉與退出碼 0／42；依 `device_name` 透過 `locale::active::format_returning_to_home` 產出文案）、`probe.rs`（`--probe-hw`）、訊號處理與啟動藍牙協調 | 不處理按鍵語意、不直接繪製 UI widget、不呼叫 `reboot`/`poweroff` | [runtime/AGENTS.md](../momoji/src/runtime/AGENTS.md) |

非模組入口（不在 `dep_rule()` 管轄內）：

- `momoji/src/main.rs` 與 `momoji/src/lib.rs` 是精簡的 CLI 分派（`--check-assets`、`--probe-hw`、`--probe-wal`）與 composition root。
- `xtask/` 是主機側工具，非 runtime 模組；其辭典格式契約見 ime 子模組 `AGENTS.md`。

## 2. 六條完整呼叫路徑

### 2.1 鍵盤輸入

```text
momoji/src/input/watcher/: spawn_input_watchers（背景執行緒、獨占 grab）
  → momoji/src/input/keyboard.rs: KeyboardStateMachine 以 linux_keycode_to_ime 譯出 KeyCode，組裝 HardwareKeyStroke
  → InputEvent::KeyStroke 經 mpsc 送主執行緒
  → momoji/src/runtime/event_loop.rs 主迴圈（收第一個事件後 drain 佇列，逐一呼叫並以 RefreshMode::merge 合併，優先序定義在 momoji/src/app/mod.rs 的 RefreshMode::merge）
  → momoji/src/app/keyboard/: WriterApp::handle_key_stroke_with_hw（無硬體測試入口為 handle_key_stroke）
  → momoji/src/app/surfaces/: active_modal() 優先處理焦點彈窗（Pairing > OverlayMenu > Recovery > EditorOverlay；OverlayMenu 非關閉鍵回 CloseAndForward 重派底層）
  → momoji/src/app/keymap.rs: resolve_key 分派為 Command／DirectEdit／RouteToIme（先由 ImeEngine 填入 EditorKeyCaps 判斷，多數按鍵不進 IME）
  → RouteToIme 時：momoji/src/app/keyboard/ime_bridge.rs: route_through_ime 呼叫 kernel::ImeEngine::handle_key（實作位於 momoji/src/ime/controller/ 的 JapaneseImeController；ImePrefs 經 &mut 傳入），outcome 由 app 套用至 buffer（ime 不直接編輯文件）
  → momoji/src/writer/buffer/ 編輯（Command／DirectEdit 亦由 app 執行；游標／刪除一律經 momoji/src/writer/cjk_rules/ 的字簇邊界）
  → 回傳 RefreshMode → runtime/event_loop.rs 合併後呼叫 render_and_flush（見 2.3）
```

熱插拔支線：`momoji/src/input/watcher/` 發出 `InputEvent::KeyboardLifecycleChanged` → `momoji/src/app/keyboard/mod.rs: handle_keyboard_lifecycle_changed`（細節見 input 子模組 `AGENTS.md` §4）。

### 2.2 藍牙連線

```text
啟動：momoji/src/runtime/mod.rs: schedule_startup_bluetooth（已有 uhid 鍵盤則採用現行身分，否則 AutoReconnect）
配對／操作：app → momoji/src/bluetooth/service/: BluetoothService::send(BtCommand)（背景 worker）
  → momoji/src/bluetooth/mtk/ 後端
  → 狀態變化以 BtEvent 經 mpsc 回傳 → momoji/src/app/timers.rs: tick_timers 輪詢 poll_events() 處理
  → momoji/src/ui/pairing_dialog.rs 渲染配對提示（PairingPrompt 等純顯示 DTO 定義於 momoji/src/kernel/bluetooth.rs）
就緒判準：D-Bus Connected ＋ input 模組確認對應的 uhid/evdev 節點實際存在（見硬體 SSOT §2）
```

### 2.3 畫面更新

```text
app 各 handler 回傳 RefreshMode → runtime/event_loop.rs: RefreshMode::merge 合併為單次刷新
  → momoji/src/app/display/scene.rs: render_and_flush
  → momoji/src/app/display/frame_prep.rs: prepare_pane_window（呼叫 momoji/src/writer/viewport/ 同步收斂視窗與快取）＋ prepare_pane_diff_marks（經 `&mut InlineDiffCache` 預先組裝唯讀 `PreparedDiffMarks`）
  → momoji/src/ui/ 的 render_* 函式（writer_view 回傳 BodyRenderOutput 含 BodyRenderMetrics 與 candidate_bar）
  → momoji/src/app/display/overlays.rs: render_overlays_and_flush → momoji/src/app/surfaces/: render_active_modals（EditorOverlay → Recovery → OverlayMenu → Pairing）
  → momoji/src/render/canvas.rs: GrayCanvas 繪製 → project_to_native（邏輯 → 原生座標的唯一變換點）
  → momoji/src/display/mod.rs: draw_gray（局部更新先以 momoji/src/render/dirty_rect.rs: plan_dirty_rects 規劃髒矩形；全畫面更新跳過）
  → momoji/src/display/fbdev/linux.rs 寫入 framebuffer ＋ momoji/src/display/hwtcon.rs 的 ioctl（僅配對 modal 渲染後呼叫 wait_for_complete，其餘非同步送出）
```

模態渲染序（`EditorOverlay → Recovery → OverlayMenu → Pairing`）即 §2.1 焦點優先序之反序（由 `momoji/src/app/surfaces/mod.rs` 單一定義衍生）。

### 2.4 存檔

```text
編輯標髒 → momoji/src/app/timers.rs: tick_timers → momoji/src/app/persistence/scheduler.rs: tick_autosave
  → 背景路徑：tick_autosave 以 effective_dirty_since() 聚合各來源判斷到期，把到期部分組成單一 job 送 momoji/src/writer/save_worker.rs，worker 執行 draft part 時呼叫 momoji/src/writer/drafts/mod.rs: write_snapshot_to_disk
  → 同步路徑：momoji/src/app/persistence/flush.rs: flush_all_dirty（強制沖刷，如休眠／退出前）先 drain 在途背景工作，再同步逐稿 flush_single_document → DraftRepository::save_snapshot → write_snapshot_to_disk；設定經 save_config → AppConfig::save_file、IME 學習經 flush_learning_now（momoji/src/ime/user_dict/）
  → momoji/src/sys_util/atomic.rs: write_atomic_* ／ sync_dir（FAT32 原子寫入／目錄同步）
```

### 2.5 睡眠／喚醒

```text
input 送出 InputEvent::PowerKey → runtime/event_loop.rs 主迴圈檢查喚醒冷卻後進 runtime/sleep.rs: run_sleep_cycle
  → 先 teardown_transient_modes(TeardownReason::Sleep)（關閉覆蓋層與選單、丟棄 Ruby IME 並收斂 Body IME），再 flush_and_save_draft_result（原稿沖刷失敗即中止休眠、留在前景警告，不可跳過）
  → momoji/src/hardware/frontlight.rs: KoboHardware::suspend_frontlight 保存並關閉前光
  → app::render_sleep_screen → display draw_gray（Gc16）＋ wait_for_complete
  → momoji/src/bluetooth/service/: prepare_suspend 向背景 worker 要停機確認
  → sync_filesystem (`runtime/board/kobo_clara_bw.rs` `libc::sync`) → momoji/src/hardware/power.rs: suspend_to_ram()
     失敗時留在 runtime/sleep.rs 的軟休眠迴圈（handle_soft_sleep_input_event，只追蹤鍵盤名、定期重試）
喚醒後：丟棄佇列殘留輸入 → find_existing_keyboard 重新探測 → hardware 讀取狀態並檢查低電量退出條件（成立時直接請求退出，不還原前光也不重繪）
  → resume_frontlight 還原前光 → momoji/src/bluetooth/service/: notify_wake(evdev_connected)
  → render_and_flush(ForceFull) 全畫面重繪
```

### 2.6 必要資產 preflight／Nickel 接管

```text
NickelMenu: Momoji / Momoji Debug
  → 短時間 cmd_output（quiet）執行 momoji/scripts/start_momoji.sh --check-assets
  → momoji/src/runtime/preflight.rs 在開啟 fbdev／輸入／D-Bus 前執行 validate_required_assets
     → render/font/: SwashFontEngine::load_from_dir_strict 驗證三份必要字型
     → ime/mozc_dict.rs: validate_required_assets 驗證辭典與接續矩陣
  → 失敗：chain_failure 執行 start_momoji.sh --show-asset-help，由 Nickel 顯示完整 momoji-release 與 drafts／user_dict／learned_freq／learned_bigram 備份提示；不執行 launcher、不停止 Nickel、不重開機
  → 成功：chain_success 以 cmd_spawn 啟動正式／除錯 launcher
     → launcher 內再次 preflight（涵蓋直接腳本啟動），成功才關 Wi-Fi、停止 Nickel
     → main.rs 正式啟動再以 strict loaders 載入資產；不得以空辭典或整份字型 fallback 降級
```

`--allow-empty-assets` 與 asset-free font loading 只屬於開發者明確指定的 host 模擬器／測試路徑，不是上述 Kobo 正式啟動流程。

## 3. 修改需求 → 從哪個檔案開始

| 需求 | 起始檔案 | 備註 |
| :--- | :--- | :--- |
| 新增／修改快捷鍵與按鍵分派 | `momoji/src/app/keyboard/`、`momoji/src/app/keymap.rs` | 先看 `handle_key_stroke` 與 `resolve_key` 的分派順序 |
| 新增焦點彈窗／對話框 | `momoji/src/app/surfaces/`、`momoji/src/ui/` | 新增 `ActiveModal` 變體後，`#[deny(clippy::wildcard_enum_match_arm)]` 由編譯器強制列出所有分派點 |
| 觸控點選、選單互動回應 | `momoji/src/app/menu/`（`touch.rs`、`actions.rs`）、`momoji/src/app/surfaces/` | 命中區域定義在對應 `ui/` layout 函式；模態觸控統一回傳 `ModalTouchResult` |
| IME 轉換、romaji、學習字頻 | `momoji/src/ime/controller/`、`momoji/src/ime/viterbi/`、`momoji/src/ime/romaji.rs`、`momoji/src/ime/user_dict/`、`momoji/src/ime/notes.rs` | 偏好變更走 `WriterApp::update_config`；靜態同音短註改由 `momoji/src/lexicon/` 經 `momoji/src/app/lexicon_adapter.rs` 注入 |
| 離線詞意／同義詞／同音短註 | `momoji/src/lexicon/`（`model.rs`、`store.rs`、`homophone/`） | 與 `ime` 雙向隔離；`AssetId::LexiconDict`（`MMLX` v1）為選填資產 |
| Mozc 二進位格式、辭典建置 | `xtask/src/main.rs`（建置端）＋ `momoji/src/ime/mozc_dict.rs`（讀取端） | 改格式須升版並要求重下載完整包；缺檔／不相容由 preflight 阻止啟動 |
| 直排／橫排版式、禁則、原稿用紙換算 | `momoji/src/writer/cjk_rules/`、`momoji/src/writer/inline_text/`、`momoji/src/writer/layout/` | 量測經 `TextMeasurer` trait，勿讓 `writer` 依賴 `render` |
| 游標移動、刪除、選取的字簇邊界 | `momoji/src/writer/cjk_rules/`、`momoji/src/writer/layout/` | 禁止以 `.chars()`／原始位元組偏移切割；生產游標移動集中於 `layout/cursor.rs` |
| 大綱／分割／差分模式（行為） | `momoji/src/app/workspace/`、`momoji/src/app/outline.rs`、`momoji/src/app/diff_mode.rs` | 檢視分別在 `momoji/src/ui/outline_view.rs`、`momoji/src/ui/split_view.rs`、`momoji/src/ui/writer_view/diff_marks.rs` |
| 畫面外觀、選單版面、對話框 | `momoji/src/ui/` 對應檢視檔 | 只改檢視不改狀態；狀態變更回 `app/` |
| 字型載入、字重、字形描畫 | `momoji/src/render/font/`（`SwashFontEngine`、`gsub.rs` 原生 OpenType `GSUB vert` 單一替換表、`sTypo` 直排基線置中、`KleeOne` → `NotoSerifJP` 逐字回退） | 變數字重與直排 `GSUB vert`／逐字回退有 real-asset 整合測試，見 [ime/AGENTS.md](../momoji/src/ime/AGENTS.md) §3 |
| 螢幕旋轉、座標換算 | `momoji/src/render/canvas.rs` | `project_to_native` 與 `native_touch_to_logical` 必須互逆，改一邊必同步另一邊 |
| 刷新波形選擇、髒矩形規劃 | `momoji/src/app/display/`、`momoji/src/render/dirty_rect.rs`、`momoji/src/display/mod.rs` 的 `Waveform` | 優先序合併在 `momoji/src/app/mod.rs` 的 `RefreshMode::merge` |
| fbdev／hwtcon ioctl、UAPI 結構 | `momoji/src/display/hwtcon.rs`、`momoji/src/display/fbdev/` | 保留 32/64 位元斷言 |
| 藍牙配對、重連、搜尋列表 | `momoji/src/bluetooth/service/`、`momoji/src/bluetooth/reconnect.rs`、`momoji/src/bluetooth/mtk/` | 勿把控制命令改回不可中斷的 zbus 呼叫 |
| evdev 讀取、熱插拔、觸控校正 | `momoji/src/input/watcher/`、`momoji/src/input/discovery.rs`、`momoji/src/input/sysfs.rs`、`momoji/src/input/touch.rs` | 事件統一經 `InputEvent` |
| 前光參數、電池遙測、suspend 底層 | `momoji/src/hardware/` | 安全上限與順序以硬體 SSOT §4 為準，本文件不重抄 |
| 存檔、復舊、WAL、原子寫入 | `momoji/src/app/persistence/`、`momoji/src/writer/drafts/mod.rs`、`momoji/src/writer/wal/`、`momoji/src/sys_util/atomic.rs` | 持久寫入走 `sys_util` 原子 helper 或指定唯一路徑（草稿唯一寫入路徑／WAL，見 writer AGENTS §1），由 repo_hygiene 直接寫入門禁限制；暫存檔與持久路徑規則見根 AGENTS.md §3 |
| 新增設定項目 | `momoji/src/config.rs`（`AppConfig`） | IME 相關偏好型別在 `kernel::ImePrefs`，值存於 `AppConfig.ime` |
| 主迴圈節奏、事件合併、退出碼、效能監控 | `momoji/src/runtime/`、`momoji/src/app/timers.rs`、`momoji/src/runtime/perf.rs` | 睡眠編排在 `runtime/sleep.rs`；定時器子系統在 `tick_timers`；`PerfIdleMonitor` 與 frame perf 記錄在 `runtime/perf.rs` |
| 新增／修改測試 | 單元測試與模組同置於 `tests.rs` 或 `tests/`；整合測試在 `momoji/tests/` | 跨模組門禁在 `momoji/tests/arch_deps.rs`、`momoji/tests/repo_hygiene/` |
| 環境變數、資產 preflight、探針模式 | `momoji/src/runtime/preflight.rs`、`momoji/src/runtime/probe.rs`、`momoji/src/sys_util/env.rs` 的 env registry／解析 | preflight 不得觸碰 fbdev／D-Bus／使用者資料；`--probe-wal` 在寫入前強制隔離 absolute home；env 名稱一律用 `ENV_*` constant 並登記，完整介面見 [environment.md](environment.md)，由 `repo_hygiene` 強制同步 |
| 打包、launcher 腳本、CI、驗證門禁、模擬器 | `.github/workflows/build-kobo.yml`、`momoji/scripts/`、`xtask/src/verify.rs`、`xtask/src/sim/`（含 `harness/`：`mod`/`backends`/`session`/`input`/`keymap` 與 `replay/`：`mod`/`parse`/`checkpoints`/`assert_state`） | 驗證門禁權威定義見 `xtask/src/verify.rs` 開頭 header |
| Kobo USB RNDIS 開發模式切換（裝置端，dev-only） | `tools/rndis/usb_rndis.sh`、`tools/rndis/nm_rndis_config` | 不進 release bundle；部署到裝置的路徑見腳本內 NickelMenu 設定，硬體事實見硬體 SSOT §5 |

### 3.1 未來擴充接縫指引（振假名 Ruby 與離線詞意／同義詞字典）

1. **振假名（Ruby）**
   - **單段內聯投影（唯一入口）**：`momoji/src/writer/inline_text/`（`mod`、`model`、`codec`、`edit`：`InlineProjectionMode`、`InlineRun::Ruby`、`ProjectedParagraph`、`PlannedParagraphEdit`、`LookupTarget`）；生產預設為 `ExplicitRuby` 嚴格解析 `｜base《reading》`（`Plain` 保留作明確 opt-out）。
   - **量測與差分**：`momoji/src/writer/cjk_rules/metrics.rs`（`measure_projected_paragraph`）與 `momoji/src/writer/diff/inline.rs`（`diff_projected_paragraph_inline_with_stats`，含 Ruby 增刪／讀音差異比對）已對接投影層。
   - **零重排旁註排版軌道與字級**：`momoji/src/writer/layout/`（`LayoutKey` 之 `ruby_scale_permille`、`annotation.rs` 事後計算 `ParagraphLayout::annotations: Option<Box<AnnotationTrack>>`）與 `momoji/src/ui/writer_view/`（直排右側旁註＋左傍線、橫排上方旁註）；`momoji/src/render/font/`（`TextStyle`）。
   - **編輯彈窗與自動振假名**：`momoji/src/app/surfaces/editor_overlay.rs` 註冊互斥 `EditorOverlay::FuriganaEdit`（低於 `Recovery`）與 `OverlayBindingToken`／衍生 `ImeTarget` 隔離，並由 `momoji/src/app/lifecycle.rs` 統一收尾；`momoji/src/app/keyboard/auto_ruby.rs` 依日本出版慣例（JIS X 4051 / JLREQ）將 `ime::CommittedConversion` 轉為漢字專屬 `｜base《reading》`（短熟語合併上限 4 字、中夾假名唯一解、片假名正規化剝離、英數混詞與 `〇〇` 跳過、大寫 `ケ` 夾漢字判定）；`momoji/src/app/surfaces/furigana_edit.rs` 處理轉換中 `Ctrl+J`/`KatakanaHiragana`（與 `Shift+Enter`）單次自動填入不開窗、`Idle` `Ctrl+J` 漢字自動選取與隔離 `RubyField` IME 原子提交／解除；`AppConfig::auto_ruby_mode`（`Ctrl+Shift+J`/`Shift+KatakanaHiragana` 與 `[ 入力 ]` 選單切換，狀態列 `[ルビ]`，轉換中 `Shift+Enter` 單次跳過）；`momoji/src/ui/furigana_overlay.rs`（`FuriganaOverlayView`／`FuriganaOverlayLayout`／`render_furigana_overlay`）繪製即時預覽卡片，並由 `app/display/overlays.rs::render_ruby_candidate_bar` 將候選字列停靠於卡片下方不遮蔽輸入框。
   - **紅線**：`DocHash`、`byte_len` 與 `\n` 分段永遠對應 raw bytes，不可經過 `inline_text`；`.index.tsv` 已升版為 `v2` 以重新量測剔除 Ruby 後的字數／格數。

2. **離線詞意／同義詞字典（Dictionary）**
   - **資產宣告與 preflight**：選填資產 `AssetId::LexiconDict`（`MMLX` v1）已宣告於 `momoji/src/assets/mod.rs`，並於 `momoji/src/runtime/preflight.rs` 窮舉覆蓋。
   - **唯讀查詢與 mmap 引擎**：`momoji/src/lexicon/`（`model.rs` 之 `LexiconQuery` / `CompositeLexicon`、`store.rs` 之 `LexiconStore::open_optional`）。維持與 `momoji/src/ime/` 雙向隔離，僅透過 `momoji/src/app/lexicon_adapter.rs` 接線。
   - **查詢彈窗與介面**：`momoji/src/app/surfaces/editor_overlay.rs` 註冊 `EditorOverlay::Lexicon`，由 `momoji/src/app/surfaces/lexicon_overlay.rs` 處理 `Ctrl+T` 叫出、辭典導向最長比對、鍵盤／觸控導覽與原子置換，並透過共用 `Arc<CompositeLexicon>`（`main.rs` 經 `load_composite_lexicon` 單次 `mmap` 並與 `app/lexicon_adapter.rs` 共用）查詢；`momoji/src/ui/lexicon_overlay.rs` 接收純借用 ViewModel 繪製詞意／類語／同音語卡片並回傳 `LexiconOverlayLayout`（遵循 `repo_hygiene` 之 32-bit 邊界檢查、`ui/` 唯讀參考與 Check 15 零可變全域規定）。

## 4. SSOT 索引 vs 呼叫者／介面

| 類別 | 權威來源 | 說明 |
| :--- | :--- | :--- |
| SSOT | [docs/hardware/kobo-clara-bw.md](hardware/kobo-clara-bw.md) | 實測硬體／OS 事實，不得以桌面 Linux 或一般 BlueZ 假設覆寫 |
| SSOT | [momoji/tests/arch_deps.rs 的 `dep_rule()`](../momoji/tests/arch_deps.rs) | 依賴邊界唯一清單；新增頂層模組須在此註冊 |
| SSOT | [momoji/tests/repo_hygiene/](../momoji/tests/repo_hygiene/main.rs) | 長期架構與倉庫衛生護欄（依賴／zbus 白名單、FAT32／LF、直接寫入、`ENV_VAR_REGISTRY`、行數與參數上限、Layer 0／1／3／4 零可變全域、`ui/` 唯讀參考） |
| SSOT | [AGENTS.md](../AGENTS.md) 與各子模組 `AGENTS.md` | 產品與品質規則 |
| SSOT | [`xtask/src/verify.rs`](../xtask/src/verify.rs) 開頭 header | 驗證分層（`--fast`／`--host`／`--ci`）、資產下載政策、涵蓋範圍回報規則 |
| SSOT | `momoji/src/kernel/` | 跨層純值型別與核心 Trait（`ImeEngine`、`ImePrefs`、`ImePhase`、`InlineClauseSpan`、`ImeCandidate`、`ImeRenderState`、`ImeKeyOutcome`、`CommittedMorpheme`、`CommittedClause`、`CommittedConversion`、`LearningSaveSnapshot`、`WritingDirection`、`WriterFontFamily`、`ScreenOrientation`、`RectF`、`KeyCode`、`HardwareKeyStroke`、`TextMeasurer`、`SysfsKeyboardNode`、`HidProbe`、`BtDeviceRow`、`BtStatusKind`、`BtErrorKind`、`BtNoticeKind`、`PairingPrompt`、`PairingPromptKind`、`PairingSummaryKind`） |
| SSOT | `momoji/src/assets/mod.rs` | 純宣告式資產 Manifest（`AssetId`、`AssetSpec`、相對路徑、必填標記、`KDMD`/`KDCN`/`MMLX` 魔數） |
| SSOT | `momoji/src/locale/mod.rs` | 編譯期 UI 文案單一切換點（`pub mod ja; pub use ja as active;`）；`locale/ja/{labels,bt,menu,notices,ui}.rs` 集中所有使用者可見文案與 `format_genko_sheets`／`UNTITLED_HEADING`／`ime_mode_badge` |
| SSOT | `momoji/src/sys_util/` | 原子寫入 helper（`atomic.rs`）、`sync_dir`、`ENV_*`／`ENV_VAR_REGISTRY`（`env.rs`）與 env 布林解析的唯一實作 |
| SSOT | `momoji/src/writer/cjk_rules/` | 字簇邊界、禁則、排版量測常數的唯一定義處 |
| SSOT | `momoji/src/config.rs` 的 `AppConfig` | 設定值的擁有者；`kernel::ImePrefs` 是型別定義，值存於 `AppConfig.ime` |
| SSOT | `momoji/src/ime/mozc_dict.rs`＋`momoji/src/ime/user_dict/` | Mozc 二進位格式（KDMD/KDCN）與 POS ID 契約（`MOZC_USER_DICT_POS_CHECKS`／`MOZC_USER_DICT_MAX_POS_ID` 由 `xtask/src/main.rs` 引用），規則見 [ime/AGENTS.md](../momoji/src/ime/AGENTS.md) |
| SSOT | `momoji/src/lexicon/store.rs`＋`momoji/src/assets/mod.rs` | 選填離線辭典格式（`MMLX` v1）與唯讀 `mmap` 邊界契約，規則見 [lexicon/AGENTS.md](../momoji/src/lexicon/AGENTS.md) |
| SSOT | `momoji/src/display/hwtcon.rs`、`momoji/src/display/fbdev/mod.rs` | ioctl 碼、UAPI 結構佈局、波形常數（不可變，見 display/AGENTS.md） |
| SSOT | `momoji/src/input/sysfs.rs`、`momoji/src/input/discovery.rs`、`momoji/src/input/mod.rs` | 裝置探測集中處與鍵盤判別基準常數的定義處 |
| SSOT | `momoji/src/bluetooth/AGENTS.md` | 雙軌 D-Bus 設計與 MTK Bluedroid 守則 |
| 呼叫者 | `momoji/src/main.rs` | 精簡 CLI 分派與 composition root |
| 呼叫者 | `momoji/src/runtime/` | Layer 6 生命週期編排：preflight、事件主迴圈、睡眠／喚醒、關閉重試與退出碼 |
| 呼叫者 | `momoji/src/app/` | 編排層：呼叫 `ime`、`writer`、`ui`、`bluetooth`、`display`、`hardware`、`locale`，不定義底層事實 |
| 介面 | `momoji/src/ui/`、`momoji/src/render/` 的公開函式與型別 | 純檢視／描畫介面：消費領域名詞型別與 `locale::active`，不持有狀態 |

## 4.1 Fork 擴充指引（新增機型 / 新增語言）

| 擴充維度 | 需實作或替換的檔案／接縫 | 不需改動的核心 |
| :--- | :--- | :--- |
| 新增硬體機型（Board） | 新增 `momoji/src/runtime/board/` 機型模組（實作 `RuntimePlatform`、`DeviceCapabilities`、`RuntimeTimings` 與資料夾／日誌策略）；依硬體實作 `DisplayBackend`（`momoji/src/display/`）、`HardwareBackend`（`momoji/src/hardware/`）、`HidProbe`／輸入監聽（`momoji/src/input/`）、`BluetoothBackend`（`momoji/src/bluetooth/`，無藍牙或內建鍵盤用 `NullBluetoothBackend`）；於 `momoji/src/main.rs` 接線新機型 | `kernel`、`locale`、`writer`、`ime`、`lexicon`、`ui`、`app`、`runtime/{event_loop,sleep,shutdown,preflight}.rs` |
| 新增語言（Locale / IME） | 新增 `momoji/src/locale/` 語系模組（與 `momoji/src/locale/ja/` 同介面）並切換 `momoji/src/locale/mod.rs` 的 `pub use ... as active;`；依需要提供 `kernel::ImeEngine` 實作（`momoji/src/ime/`）與對應 `TypesetProfile`（`momoji/src/writer/cjk_rules/profile.rs`）；若字型／辭典檔不同，同步更新 `momoji/src/assets/mod.rs` 與 `momoji/src/render/font/` `LangSysTag` | `sys_util`、`display`、`hardware`、`input`、`bluetooth`、`runtime/board/`、`ui` 版面與 `app` 協調流程 |

## 5. 建置與驗證指令

> 驗證分層與回報規則的權威定義在 [`xtask/src/verify.rs`](../xtask/src/verify.rs) 開頭 header；本節只是速查表。

| 指令 | 涵蓋範圍 | 資產缺失時 |
| :--- | :--- | :--- |
| `cargo xtask verify`（預設 `--fast`） | fmt、host／cross-target Clippy、`arch_deps`／`repo_hygiene` guard tests、tree ban | 不使用資產；不跑其餘 workspace tests、packer tests 或 simulator |
| `cargo test --workspace` | workspace tests；real assets 預設必要 | 缺資產即失敗；未設旗標不代表允許跳過 |
| `MOMOJI_REQUIRE_REAL_ASSETS=0 cargo test --workspace` | 明確要求的 partial workspace tests | real-asset tests 可跳過，結果只能回報為部分覆蓋 |
| `MOMOJI_REQUIRE_REAL_ASSETS=1 cargo test --workspace` | 明確要求完整 real-asset workspace tests（與預設相同） | real-asset tests 因缺資產失敗 |
| `cargo xtask verify --host`／`--ci` | `--fast` 加上強制 real-assets workspace tests、packer tests、simulator | 缺資產失敗 |

- 最終測試／交付（含雲端 AI）：先 `prepare-assets`（允許下載）再 `cargo xtask verify --host`；只過 `--fast` 不算完成。`--ci` 僅供 GitHub Actions。權威規則見 [`xtask/src/verify.rs`](../xtask/src/verify.rs) header。
- 硬體相關變更另依[實機驗收矩陣](hardware/kobo-clara-bw-acceptance-matrix.md)的對應案例驗收；`verify --host` 通過不能取代實機驗收。
- GitHub CI（[`.github/workflows/build-kobo.yml`](../.github/workflows/build-kobo.yml)）：`test-host` 先以 `cargo fmt --all -- --check` 快速失敗，建置或還原資產快取（`target/momoji-assets`、`target/asset-cache`）後執行單一門禁 `cargo xtask verify --ci`（與本機 `--host` 同為真資產門禁）；`build-kobo-armv7` 共用同一快取建置 ARMv7 release bundle。
- ARMv7 正式建置固定 `-C target-cpu=cortex-a53`（[`.cargo/config.toml`](../.cargo/config.toml)；唯一實測機型 N365 = MT8110 Cortex-A53，見 [hardware SSOT](hardware/kobo-clara-bw.md) §1）：啟用 NEON/VFPv4 codegen 與 A53 排程調校，binary 不可在 generic ARMv7 裝置執行；x86_64 host/sim 不受影響。
- Real-asset 測試預設要求完整資產：未設定 `MOMOJI_REQUIRE_REAL_ASSETS` 或設為 `1`/`true`/`yes`/`on` 時，缺任一資產（Mozc 辭典或 Noto 字型）立即 `panic!`；只有明確設為 `0`/`false`/`no`/`off` 才允許 partial tests 跳過缺資產項目，其他無效值一律報錯而不得視為 false（權威定義見 `xtask/src/verify.rs` header 與 [environment.md](environment.md)）。`cargo xtask verify --host`/`--ci` 一律替 workspace 測試設定 `MOMOJI_REQUIRE_REAL_ASSETS=1`，且模擬器不帶 `--allow-empty-assets`，缺資產時直接失敗（執行前先備資產，見下方 `prepare-assets`）；`--fast` 不觸及資產。
- 診斷工具：裝置上 `momoji --probe-hw`（唯讀，不停止 Nickel）、`momoji --check-assets`（在開啟 fbdev／輸入／D-Bus／使用者資料前唯讀驗證必要字型與辭典）；LLM context 打包用 `python3 pack_for_llm.py`。
- `cargo xtask verify --host` 與 `--ci` 也會執行 `python3 -B -m unittest tests/test_pack_for_llm.py`，確保 LLM context 打包工具沒有退化；`--fast` 不執行 Python 測試。所有成功的 verify 模式最後都會列出 coverage；`--fast` 明確標示 general workspace tests、packer tests、simulator 為 `NOT_RUN`，real assets 為 `NOT_CHECKED`。

```bash
# 字型＋Mozc 辭典資產（需網路＋curl）
cargo run --release -p xtask -- prepare-assets
cargo run --release -p xtask -- prepare-assets --out-dir dist/.adds/momoji/assets
cargo run -p xtask -- prepare-fonts [--out-dir <dir>]
cargo run -p xtask -- compile-mozc  [--out-dir <dir>] [--cache-dir <dir>]
# real-asset 測試與模擬器（輸出至 target/sim-output；verify --host/--ci 會生圖並全等比對 tests/replay/golden-manifest.txt，僅 real assets 模式，資產指紋須相符）
MOMOJI_REQUIRE_REAL_ASSETS=1 cargo test --workspace
MOMOJI_REQUIRE_REAL_ASSETS=0 cargo test --workspace   # 明確 partial tests；不得回報為完整覆蓋
cargo xtask sim
cargo xtask sim --list
cargo xtask sim --scenario 02_ime
cargo xtask sim --allow-empty-assets --no-png   # 僅開發用 host 模擬器的明確 asset-free 模式；Kobo 正式啟動不允許（verify --host/--ci 不帶此旗標）
cargo xtask sim --update-golden   # 人工審核 target/sim-output 圖片差異後才可重生 golden 基準
# IME Open-Set 離線量化盲測（青空文庫現代假名遣い小說；輸出至 gitignored target/ime-eval/）
python3 tools/ime_eval/fetch_aozora_corpus.py --out target/ime-eval/aozora_open_set.tsv --total 600 --audit 200 --seed 20261222
cargo run --release -p xtask -- ime-eval --corpus target/ime-eval/aozora_open_set.tsv --report target/ime-eval/report.md --errors target/ime-eval/error_cases.tsv
# Kobo ARMv7 交叉建置（CI 使用 cross 容器並自動偵測 linker）
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=arm-linux-musleabihf-gcc \
  cargo build --release -p momoji --target armv7-unknown-linux-musleabihf
```

## 維護規則

- 新增頂層模組或入口函式（`spawn_*`、`handle_*`、`render_and_flush`、`flush_*`）、新增 `InputEvent`/`BtCommand` 變體、呼叫鏈步驟增刪或先後改變、責任在模組間移動、SSOT 檔案搬移／更名時，同步更新 §1–§3、§5 對應列。
- 本文件不寫數值、常數與邊界清單，只連結 SSOT。
