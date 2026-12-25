# Momoji 架構重構路線圖（`refactor-roadmap.md`）

> 本文件記錄重構的已定案架構決策、目標 6 層分層 DAG、Phase 0–6 進度追蹤與各階段 Handoff Notes。
> 硬體／OS 事實仍以 [`docs/hardware/kobo-clara-bw.md`](hardware/kobo-clara-bw.md) 為唯一權威來源（SSOT）；模組邊界門禁以 `momoji/tests/arch_deps.rs` 與 `momoji/tests/repo_hygiene.rs` 為準。

## 1. 已定案架構決策

1. **`assets/` 分層（採方案 A：純 Manifest ＋ Layer 6 窮舉驗證）**
   - Layer 1 `assets/` 為純宣告式 Manifest（定義 `AssetId`、檔名路徑、必填／選填、魔數），不呼叫任何上層領域引擎。
   - Layer 6 `runtime/preflight.rs` 對 `AssetId::ALL` 進行窮舉 `match`，呼叫 `render`、`ime`、`lexicon` 等引擎的 strict loader 執行完整結構驗證。
   - 後續 Phase 1 將目前位於 `momoji/src/config.rs` 的 `WriterFontFamily::asset_file` 檔名規則集中移入 `assets/`。

2. **切斷 `bluetooth -> input`（抽取 `HidProbe` 至 `kernel/`）**
   - 於 Layer 0 `kernel/` 定義純資料 `SysfsKeyboardNode` 與唯讀 `HidProbe` trait。
   - `momoji/src/input/sysfs.rs` 維持 `/sys/class/input` 探測與 4-key baseline 的唯一 SSOT 實作，由 `runtime/` 注入給 `bluetooth`，徹底移除 `bluetooth -> input` 依賴。

3. **Frame-Prep 歸屬（混合分工：視窗收斂進 `writer/`、畫面組裝進 `app/`）**
   - `WriterViewport`、`BodyInsets`（頁邊距幾何規格）與 `pre_materialize_visible_window` 收斂迴圈歸入 `writer/viewport.rs`。
   - `app/display/frame_prep.rs` 負責組裝 `ImeRenderState`、`PhantomDeletionGap` 與 Diff 上下文，產出不可變 `PreparedPaneFrame` 交給純唯讀 `ui/writer_view`。
   - 後續 Phase 2 同步以 ViewModel／純資料下沉切斷 `ui -> bluetooth`，並消滅重複的 `TextMeasurer` 橋接閉包。

4. **全域狀態、文件雜湊與 Modal 語意不變量**
   - **可變全域／執行緒區域狀態禁令**：`kernel/`、`sys_util/`、`ui/` 嚴禁 `thread_local!`、`static mut` 與具內部可變性的 `static`（含 `Cell`／`RefCell`／`UnsafeCell`／`Mutex`／`RwLock`／`Atomic*`）。放行純唯讀單次初始化 `OnceLock<T>`（`T` 不可含內部可變性）。
     - `sys_util/`（原 `sys_util.rs`）的 `PERF_BODY_RENDER`（`thread_local!`）列為 **Phase 2 移除清單**。
     - `writer/diff.rs` 的 `LAST_INLINE_PERF`（`thread_local!`）列為 **Phase 3 移除清單**。
   - **原稿雜湊與索引相容性**：`DocHash` 與 `byte_len` 嚴格對應正規化原稿 raw bytes，`inline_text` 投影不可介入；`.index.tsv`（`# momoji-draft-index-v1`）維持不變，直至未來正式啟用 Ruby 語法改變字數／格數統計時才升版為 `v2`。
   - **Modal 焦點穿透語意**：Phase 5 `ModalSurface` 的按鍵回傳必須區分 `Consumed`、`CloseOnly`、`CloseAndForward`，完整保留 `OverlayMenu` 優先序高於 `RecoveryModal` 且首鍵穿透給底層 `OutlineList`／`Editor` 的既有語意。

---

## 2. 目標 6 層分層架構（單向 DAG）

```text
Layer 0  kernel/                        純領域值型別與核心 Trait（零 I/O、零狀態、零外部依賴；含 HidProbe / TextMeasurer / 方向與鍵碼型別）
   ▲
Layer 1  sys_util  +  assets/           無狀態 OS/FAT32/mmap/LruCache 基礎設施；純宣告式 AssetId Manifest
   ▲
Layer 2  display, hardware, input, bluetooth   硬體與系統 I/O 驅動（互不相依；bluetooth 改經注入之 HidProbe）
   ▲
Layer 3  config, render, writer, ime, lexicon/ 獨立領域引擎（嚴禁互訪；writer 含 viewport.rs 與 inline_text.rs；lexicon/ 採 mmap 唯讀詞意／同義詞查詢）
   ▲
Layer 4  ui                             純檢視層（僅收不可變參考輸入＋GrayCanvas＋TextMeasurer，嚴禁狀態與領域動作；切斷 ui -> bluetooth）
   ▲
Layer 5  app                            編排層（子協調器＋app/surfaces/ 之 ActiveModal/ModalSurface＋app/display/frame_prep.rs）
   ▲
Layer 6  runtime/  +  main.rs           事件主迴圈、睡眠機、runtime/preflight.rs 窮舉驗證；main.rs 極簡為 CLI 分派與 Composition Root
```

---

## 3. Phase 0–6 進度追蹤表

| 階段 | 狀態 | 範圍 | 核心驗收指標 |
| :--- | :---: | :--- | :--- |
| **Phase 0：先架護欄** | `[x]` | 強化 `tests/support/src/rust_lex.rs`（item-level `#[cfg(test)]` 遮罩與產品行數計算）與 `momoji/tests/repo_hygiene.rs`（新增產品行數棘輪、`too_many_arguments` 棘輪、`kernel/`/`sys_util/`/`ui/` 可變全域狀態禁令）；不動業務邏輯。 | `cargo xtask verify` 全綠；棘輪基線鎖定並記錄於下方 Handoff Notes。 |
| **Phase 1：下沉 `kernel/` 與抽出 `assets/`** | `[x]` | 建立 `kernel/` 移入跨層純型別、`SysfsKeyboardNode`/`HidProbe` 與 `TextMeasurer`（`SwashFontEngine` 實作之）；建立 Layer 1 `assets/` 集中 `WriterFontFamily::asset_file` 等 Manifest。 | `arch_deps.rs` 移除 `writer -> ime`、`input -> ime`、`config -> ime`、`bluetooth -> input`（另順帶移除 `writer -> config`、`render -> config`）。 |
| **Phase 2：淨化 `ui` 與 `sys_util`** | `[x]` | 移除 `sys_util.rs` 的 `PERF_BODY_RENDER`（清零 `MUTABLE_GLOBAL_STATE_ALLOWLIST`）；`WriterViewport`/`BodyInsets`/`pre_materialize_visible_window` 移入 `writer/viewport/`；`app/frame_prep.rs` 產出 `PreparedWindow`／`DiffRenderContext`；`ui` 改純唯讀輸入並切斷 `ui -> bluetooth` 與 `ui -> assets`。 | `ui` 無 `&mut` 業務／快取參數；`sys_util`/`ui` 零可變全域豁免；模擬器與繪圖測試全綠。 |
| **Phase 3A：Ruby 前置投影層與拆解 `layout`／`layout_cache`** | `[x]` | 建立 `writer/inline_text.rs`（`Plain` 模式 100% 相容，`DocHash`／`byte_len` 維持 raw bytes，`.index.tsv` 維持 `v1`）；整併拆分 `writer/layout.rs` 與 `writer/layout_cache.rs` 為 `writer/layout/`（7 子模組，均 ≤ 600 產品行）並消除 `move_cursor_horizontal` 多參數 allow。 | `writer/layout.rs` 與 `writer/layout_cache.rs` 退出 `LEGACY_MAX_LINES_MOMOJI`；`TOO_MANY_ARGUMENTS` 14 → 13；模擬器 7/7（35 幀）全綠。 |
| **Phase 3B：拆解 `writer/` 其餘巨檔並接線 `inline_text`** | `[x]` | 拆分 `writer/buffer.rs`、`wal.rs`、`diff.rs`、`cjk_rules.rs`、`paragraph_tree/` 至 ≤ 600 產品行；移除 `writer/diff.rs` 的 `LAST_INLINE_PERF`（`thread_local!`）；接線 `cjk_rules`／`diff` 至 `inline_text`（`DocHash`／`byte_len` 維持 raw bytes）。 | `writer/` 全數退出 `LEGACY_MAX_LINES_MOMOJI` 且納入 Check 15；Check 14 13 → 11；編輯、禁則、WAL、diff 測試全綠。 |
| **Phase 4：獨立 `lexicon/` 與拆解 `ime/`** | `[x]` | 拆分 `ime/controller.rs`、`ime/user_dict.rs`；建立 `lexicon/`（`ByteBacking` mmap）與查詢介面，透過 trait 反轉與 `ime` 解耦，移除 `ime/homophone_notes.rs` 暫時鎖定。 | `ime` 與 `lexicon` 互不依賴；`KDMD`/`KDCN` 與 `ime-eval` 基準不退化。 |
| **Phase 5：解構 `app/`、`main.rs` 與驅動巨檔** | `[ ]` | **5A `[x]`**：抽離 Layer 6 `runtime/`（含 `preflight.rs`、事件迴圈、睡眠機與關閉退出碼 `0`/`42`）、瘦身 `main.rs`（180 行）、拆解全部非 `app/` 歷史巨檔（`sys_util/`、`hardware/`、`render/font/`、`input/watcher/`、`bluetooth/{agent,service,mtk/adapter,mtk/connect}/`）並消除全部非 `app/` 的 `too_many_arguments`（11 → 1）。<br>**5B `[x]`**：拆解剩餘 5 個 `app/` 巨檔為封裝子協調器（`workspace/`、`persistence/`、`display/` 含 `frame_prep.rs` 與 `overlays.rs`、`keyboard/`、`menu/`），並以 `WriterAppDeps` 消除最後 1 處 `too_many_arguments`（1 → 0）；`LEGACY_MAX_LINES_MOMOJI` 與 `MAX_TOO_MANY_ARGUMENTS_MOMOJI` **正式歸零**。<br>**5C `[ ]`**：建立 `app/surfaces/` 統一 `ModalSurface` 分派棧（支援 `Consumed`/`CloseOnly`/`CloseAndForward`）。 | `momoji/src/main.rs` < 250 行（達成 180 行）；`runtime/` 具主機生命週期單元測試；全 `momoji/src/` 100% 產品檔 ≤ 600 行且零 `too_many_arguments`（5B 已達成）。 |
| **Phase 6：收緊門禁與精簡文件** | `[ ]` | 清空 `LEGACY_MAX_LINES_*` 與 `TOO_MANY_ARGUMENTS_ALLOWLIST`；關鍵分派 enum 啟用 `#[deny(clippy::wildcard_enum_match_arm)]`；精簡已自動化之規範文件，保留硬體與持久化鐵律。 | 完整 `prepare-assets` ＋ `cargo xtask verify --host`、模擬器 golden 與實機驗收全綠。 |

---

## 4. 各 Phase Handoff Notes

### Phase 0 Handoff Notes（已完成）
- **狀態**：`[x]` 完成（僅強化測試門禁與建立路線圖，未開新分支，未修改 `momoji/src/` 或 `xtask/src/`）。
- **變動檔案**：
  - `docs/refactor-roadmap.md`（新增）
  - `tests/support/src/rust_lex.rs`（新增 item-level `find_cfg_test_ranges`、`apply_char_ranges`、`mask_test_code`、`count_product_lines` 與單元測試）
  - `momoji/tests/repo_hygiene.rs`（改用共用 `mask_test_code`／`count_product_lines`，新增 Checks 13–15 與單元測試）
- **棘輪基線實測數據**：
  - **Check 13 產品行數棘輪**（排除 `tests.rs`／`tests/` 與 item-level `#[cfg(test)]`）：
    - `momoji/src/`：新檔上限 **600 行**；`LEGACY_MAX_LINES_MOMOJI` 共 **26 檔**：
      `app/display.rs` (1089), `app/keyboard.rs` (807), `app/menu.rs` (762), `app/persistence.rs` (1247), `app/workspace.rs` (1427), `bluetooth/agent.rs` (1452), `bluetooth/mtk/adapter.rs` (671), `bluetooth/mtk/connect.rs` (767), `bluetooth/service.rs` (1002), `hardware.rs` (1146), `ime/controller.rs` (1180), `ime/homophone_notes.rs` (848，暫鎖至 Phase 4), `ime/user_dict.rs` (943), `input/watcher.rs` (661), `main.rs` (957), `render/font.rs` (760), `sys_util.rs` (890), `ui/writer_view/viewport.rs` (836), `writer/buffer.rs` (1420), `writer/cjk_rules.rs` (845), `writer/diff.rs` (1038), `writer/layout.rs` (1099), `writer/layout_cache.rs` (1475), `writer/paragraph_tree/mod.rs` (809), `writer/paragraph_tree/snapshot_diff.rs` (649), `writer/wal.rs` (1216)。
    - `xtask/src/`：新檔上限 **700 行**；`LEGACY_MAX_LINES_XTASK` 共 **3 檔**：
      `ime_eval.rs` (1642), `sim/harness.rs` (1118), `sim/replay.rs` (1190)。
  - **Check 14 `clippy::too_many_arguments` 棘輪（非測試 `momoji/src/`）**：
    - 總計鎖定 **14 處**（10 檔）：`app/mod.rs` (1), `display/fbdev/linux.rs` (1), `display/mod.rs` (2), `hardware.rs` (1), `input/watcher.rs` (1), `render/canvas.rs` (1), `render/font.rs` (3), `writer/drafts/recovery.rs` (1), `writer/layout_cache.rs` (1), `writer/wal.rs` (2)。
    - 備註：原始文字搜尋共有 15 處，其中 `momoji/src/display/mod.rs:60` 位於 `#[cfg(test)] impl DisplayBackend for NullDisplay` 內，經 item-level `mask_test_code` 正確歸入測試碼排除。
  - **Check 15 可變全域／執行緒區域狀態禁令（`kernel/`、`sys_util/`、`ui/`）**：
    - 暫時豁免僅 **1 處**：`sys_util.rs` (1) 即 `PERF_BODY_RENDER`（`thread_local!`，將於 Phase 2 移除並清空豁免清單）。
    - 另記錄 `writer/diff.rs` 內有 `LAST_INLINE_PERF`（`thread_local!`），列為 Phase 3 移除目標。
- **交接注意事項**：
  - `momoji/tests/repo_hygiene.rs` 的 `DIRECT_WRITE_ALLOWLIST` 具備 stale-entry 檢查，後續拆分 `writer/wal.rs`、`hardware.rs`、`main.rs` 時須同步更新。
  - `LEGACY_MAX_LINES_*`、`TOO_MANY_ARGUMENTS_ALLOWLIST`、`MUTABLE_GLOBAL_STATE_ALLOWLIST` 均會在檔案縮小或移除違規後提示 stale entry，請隨階段主動收緊。
  - Phase 0 僅跑 `cargo xtask verify`（`--fast` 層），尚未跑 real-asset workspace 測試與模擬器（本輪未動任何業務邏輯）。

### Phase 1 Handoff Notes（已完成）
- **狀態**：`[x]` 完成（建立 Layer 0 `kernel/` 與 Layer 1 `assets/`，切斷 6 條跨層依賴邊；未提前進行 Phase 2 `ui` 改造或 Phase 3 `writer` 拆檔）。
- **新增模組與公開介面**：
  - `momoji/src/kernel/`（Layer 0，零內部依賴、零 I/O、零可變狀態；已加入 `STATE_FREE_TOP_MODULES`）：
    - `geometry.rs`：`ScreenOrientation`、`RectF`
    - `typography.rs`：`WritingDirection`、`WriterFontFamily`（不含檔名規則）、`FONT_SIZE_*`、`FONT_WEIGHT_*`、`clamp_font_size`、`clamp_font_weight`、`font_weight_variable_axis`、`font_weight_jp_label`、`TextMeasurer` trait（含測試用閉包 blanket impl）
    - `input.rs`：`PhysicalKeyboardLayout`、`SpaceWidthMode`、`VerticalImeArrowMode`、`KeyCode`、`HardwareKeyStroke`、`ImePrefs`
    - `hid.rs`：`SysfsKeyboardNode`、`HidProbe` trait、`NoopHidProbe`
  - `momoji/src/assets/mod.rs`（Layer 1，純宣告式 Manifest，依賴僅限 `kernel`、`sys_util`）：
    - `ASSETS_SUBDIR`、`FONTS_SUBDIR`、`IME_SUBDIR`、`MOZC_DICT_MAGIC`、`MOZC_DICT_VERSION`、`MOZC_CONN_MAGIC`
    - `AssetSpec`、`AssetId`（含 `ALL`，順序鎖定與 `golden-manifest.txt` 一致）、`AssetId::from_font_family`、`AssetId::spec`（`#[deny(clippy::wildcard_enum_match_arm)]`）、`path_under_base`、`path_under_assets`、`font_asset_spec`、`font_file_name`
- **已移除的依賴邊（`momoji/tests/arch_deps.rs::dep_rule`）**：
  - `writer -> ime`、`input -> ime`、`config -> ime`、`bluetooth -> input`
  - 額外一併切斷：`writer -> config`、`render -> config`（`SwashFontEngine` 直接實作 `kernel::TextMeasurer`，`render/font.rs` 透過 `assets::font_file_name` 與 `kernel::clamp_font_weight`／`font_weight_variable_axis` 解除對 `config` 依賴）
- **其餘關鍵接線**：
  - `momoji/src/input/sysfs.rs` 保留為 `/sys/class/input` 唯一 SSOT，新增 `SysfsHidProbe` 實作 `kernel::HidProbe`，於 `main.rs` 注入 `MtkBluedroidBackend` 與 `BluetoothService::spawn`。
  - `render/font/`（原 `render/font.rs`）新增 `SwashFontEngine::validate_font_file`（保留 `"required font "` 錯誤前綴）與 `impl TextMeasurer for SwashFontEngine`；`app/timers.rs`、`app/keyboard.rs` 與 `ui/writer_view/{mod,horizontal,vertical,viewport}.rs` 等處的 `TextMeasurer` 橋接閉包已移除並改傳 `&mut self.fonts`／`fonts`。
  - `momoji/src/main.rs::validate_required_assets` 與 `xtask/src/sim/mod.rs::find_missing_assets` 皆對 `AssetId::ALL` 迭代並檢查 `id.spec().required`；`validate_required_assets` 加上 `#[deny(clippy::wildcard_enum_match_arm)]`。
  - 所有搬移型別皆已移除舊模組路徑 re-export，呼叫端統一自 `kernel::*` 匯入。
- **棘輪更新（`LEGACY_MAX_LINES_MOMOJI`／`LEGACY_MAX_LINES_XTASK`，無任一上限上調、無檔案跌破 600 行）**：
  - `app/keyboard.rs`: 807 → 803
  - `bluetooth/mtk/connect.rs`: 767 → 766
  - `ime/controller.rs`: 1180 → 1119
  - `main.rs`: 957 → 951
  - `render/font.rs`: 760 → 755
  - `ui/writer_view/viewport.rs`: 836 → 831
  - `writer/layout.rs`: 1099 → 1069
  - `writer/layout_cache.rs`: 1475 → 1474
  - `xtask/src/sim/harness.rs`: 1118 → 1117
- **交接注意事項（給 Phase 2）**：
  - `render -> config` 與 `writer -> config` 已清除，Phase 2 只需專注移除 `sys_util.rs` 的 `PERF_BODY_RENDER`、搬遷 `WriterViewport`／`BodyInsets`／`pre_materialize_visible_window` 至 `writer/viewport.rs`、建立 `app/display/frame_prep.rs`（`PreparedPaneFrame`），並將 `ui` 改為純唯讀輸入且切斷 `ui -> bluetooth`。
  - `render/font.rs` 內的 `load_fonts` 與 `resolve_font` 已整理好以符合行數上限，但仍屬 Phase 5 拆分目標（755 行）。
  - `bluetooth/service.rs` 維持 1002 產品行（`#[cfg(test)]` 內的修改不影響產品行數）。

### Phase 2 Handoff Notes（已完成）
- **狀態**：`[x]` 完成（未開新分支，未提前進行 Phase 3 `writer` 其餘巨檔拆分或 Phase 5 `app/` 大拆；已同步切斷 `ui -> bluetooth` 與 `ui -> assets`）。
- **關鍵介面與新模組**：
  - `momoji/src/kernel/bluetooth.rs`：下沉純顯示 DTO（`BtDeviceRow`、`PairingPrompt`、`PairingPromptKind`、`BT_STATUS_IDLE`），由 `kernel/mod.rs` re-export；`bluetooth/mod.rs` 不再保留舊 re-export。
  - `momoji/src/writer/viewport/`（拆為 4 個 ≤ 600 行子模組，取代原 `ui/writer_view/viewport.rs`）：
    - `mod.rs`：`BodyInsets`（`DEFAULT` 頁邊距與 `vertical_rows_per_col`）、`WriterTypography`、`LayoutConstraint`、`BodyGeometry`、`FollowAnchor`、`WriterViewport`（含 `refresh_after_layout_refinement`）
    - `overlay.rs`：中性 IME DTO（`InlineClauseSpan`、`InlineOverlayInput`、`TransientOverlayRequest`）、`SubParagraph`、`ParagraphPatch`、`TransientOverlay`
    - `window.rs`：虛擬座標換算、`AutoFollowTarget`、`pre_materialize_visible_window`、`resolve_cached_start_unit`
    - `prepare.rs`：`PreparedCursor`、`PreparedWindow`（含 `paragraph_layout` 與 `overflow_layouts` 防 LRU 逐出 panic）、`WindowPrepInput`、`prepare_visible_window`
  - `writer/layout_cache.rs`（Phase 3A 已整併至 `momoji/src/writer/layout/`）：新增唯讀 `cached_paragraph_layout(&self, para_idx)` 並移除未使用的 `para_info`。
  - `momoji/src/app/display/frame_prep.rs`（Phase 2 原落位 `app/frame_prep.rs`，避免擴大 `app/display.rs`）：`PanePrepRequest`、`single_pane_body_rect`、`prepare_pane_window`（回傳 `(PreparedWindow, prep_us)`）、`build_pane_diff_context(&Workspace, PaneId)`、`WriterApp::writer_typography`。
  - `momoji/src/ui/writer_view/`：`render_writer_body(&mut GrayCanvas, &mut SwashFontEngine, &PreparedPaneFrame)` 與 `render_writer_screen(&mut GrayCanvas, &mut SwashFontEngine, &PreparedScreenFrame)` 改純唯讀輸入，並明確回傳 `BodyRenderOutput { metrics: BodyRenderMetrics, candidate_bar }`（取代 `sys_util::PERF_BODY_RENDER`）。
- **已移除的依賴邊（`momoji/tests/arch_deps.rs::dep_rule`）**：
  - `ui -> bluetooth`、`ui -> assets`（`ui` 允許清單縮減為 `["kernel", "sys_util", "ime", "config", "render", "writer"]`）。
- **棘輪更新（`momoji/tests/repo_hygiene.rs`）**：
  - Check 15 `MUTABLE_GLOBAL_STATE_ALLOWLIST` **清零**（`sys_util.rs` 之 `PERF_BODY_RENDER` 移除；`kernel/`、`sys_util/`、`ui/` 全區 `thread_local!` 歸零）。
  - Check 16 新增 `ui_layer_forbids_mutable_business_or_cache_refs`（禁止 `ui/` 非測試碼出現 `&mut`／`&'a mut` 的 `WriterViewport`、`PaneLayoutCache`、`WriterDocumentBuffer`、`JapaneseImeController`、`DraftRepository`）。
  - Check 13 `LEGACY_MAX_LINES_MOMOJI`（26 → 25 檔）：移除 `ui/writer_view/viewport.rs`；下修 `app/display.rs` 1089 → 1083、`bluetooth/agent.rs` 1452 → 1451、`sys_util.rs` 890 → 869、`writer/layout_cache.rs` 1474 → 1469；`LEGACY_MAX_LINES_XTASK` 下修 `sim/harness.rs` 1117 → 1116。
- **交接注意事項（給 Phase 3）**：
  - Phase 3 可直接著手拆解 `writer/` 其餘超標檔（含 `writer/layout_cache.rs` 1469 行），並移除 `writer/diff.rs` 的 `LAST_INLINE_PERF`（`thread_local!`）。
  - `writer/viewport/` 4 個子模組皆遠低於 600 行，Phase 3 導入 `inline_text.rs` 與旁註軌道欄位時可保持 `writer` 對 `ime` 零依賴（沿用 `InlineOverlayInput` 中性 DTO）。
  - 原定 `app/display/frame_prep.rs` Phase 2 暫落位為 `app/frame_prep.rs`，已於 Phase 5B 整併回 `momoji/src/app/display/frame_prep.rs`。

### Phase 3A Handoff Notes（已完成）
- **狀態**：`[x]` 完成（僅執行 Phase 3A；未動 `writer/buffer.rs`、`wal.rs`、`diff.rs`、`cjk_rules.rs`、`paragraph_tree/`；未執行 `git commit`）。
- **新增／整併模組與公開介面**：
  - `momoji/src/writer/inline_text.rs`（Ruby 前置單段唯一投影層，Plain 模式下零配置借用）：
    - `InlineProjectionMode`（`#[default] Plain`）、`InlineRun`（`Plain { raw_range }`／預留 `Ruby { raw_range, base_range, ruby_range }`，含 `raw_range`/`base_range`/`ruby_range`/`is_ruby`/`base_text`/`ruby_text`）
    - `ProjectedParagraph<'a>`（`from_runs`/`raw_text`/`mode`/`runs`/`has_ruby`/`is_plain_identity`/`visible_base_text`/`snap_raw_offset_to_editable`/`visible_cluster_boundaries`）
    - `project_paragraph`、`project_paragraph_with_mode`
    - **架構紅線**：`DocHash`、`byte_len` 與 `\n` 分段永遠對應正規化後原稿 raw bytes，不得經過 `inline_text`；`.index.tsv`（`# momoji-draft-index-v1`）維持 `v1` 不升版，待未來正式啟用 Ruby 語法改變字數／格數統計時才升版 `v2`。
  - `momoji/src/writer/layout/`（整併取代原 `writer/layout.rs` 與 `writer/layout_cache.rs`；全部由 `writer/mod.rs` 統一 re-export，移除 `writer::layout_cache` 子模組）：
    - `model.rs`：`CursorMoveDirection`、`HorizontalLayoutSpec`、`LayoutKey`（預留 `ruby_scale_permille: u16`、`ruby_font_scale`/`with_ruby_scale`/`horizontal_spec`）、`ViewportAnchor`、`ParagraphInfo`、`UnitParaLocation`、`PlacedVerticalChar`/`VerticalPlacement`、`PlacedHorizontalChar`/`HorizontalPlacement`、`PhantomDeletionGap`/`PhantomLayoutView`、`VerticalClusterStop`/`HorizontalClusterStop`、`PlacedVerticalItem`/`PlacedHorizontalItem`、`DEFAULT_RUBY_FONT_SCALE`、`PlacedRubyAnnotation`、`AnnotationTrack`、`ParagraphPlaced`、`ParagraphLayout`（預留 `annotations: Option<Box<AnnotationTrack>>`，Plain 模式下為 `None` 零配置）
    - `vertical.rs`：`place_vertical*`、`place_vertical_projected_with_policy`、`measure_vertical_paragraph_units*`、`measure_vertical_projected_units_with_policy`
    - `horizontal.rs`：`DynMeasurer`（`pub(crate)`）、`place_horizontal*`、`place_horizontal_projected_with_measurer`（接收 `&mut dyn TextMeasurer`）、`measure_horizontal_paragraph_units*`、`measure_horizontal_projected_units_with_measurer`
    - `index.rs`／`index_edit.rs`：`BlockedParagraphIndex` 分塊前綴索引與批次差異編輯套用
    - `cache.rs`：`ParagraphLru`、`PaneLayoutCache`（內部經 `project_paragraph` 呼叫 `*_projected_*`）
    - `cursor.rs`：`HorizontalCursorMoveArgs`、`vertical_stop_at`/`horizontal_stop_at`（`pub(crate)`）、`PaneLayoutCache::cursor_start_unit_buf`/`move_cursor_vertical_rl`/`move_cursor_horizontal`（已消除 `#[allow(clippy::too_many_arguments)]`，並於 `step_cursor_cluster` 註記未來跳過 Ruby 標記接縫）
    - `tests/`（`mod.rs`、`layout.rs`、`cache.rs`）：歸納原 `layout.rs` 內 `#[cfg(test)]` 之 `move_cursor_vertical_rl`/`move_cursor_horizontal` 參考函式與既有／新增單元測試
- **同步調整呼叫端**：
  - `momoji/src/writer/mod.rs`、`momoji/src/writer/viewport/{mod,window,overlay,prepare}.rs`（改自 `writer::layout` 匯入並沿用 `project_paragraph` + `*_projected_*` + 共用 `vertical_stop_at`/`horizontal_stop_at`）
  - `momoji/src/app/keyboard/`（原 `app/keyboard.rs`，改用 `self.writer_typography()` 與 `HorizontalCursorMoveArgs`）
- **棘輪更新（`momoji/tests/repo_hygiene.rs`）**：
  - Check 13 `LEGACY_MAX_LINES_MOMOJI`（25 → 23 檔）：移除 `writer/layout.rs` (1069) 與 `writer/layout_cache.rs` (1469)；下修 `app/keyboard.rs` 803 → 802。
  - Check 14 `MAX_TOO_MANY_ARGUMENTS_MOMOJI`（14 → 13）：移除 `writer/layout_cache.rs` (1)（`TOO_MANY_ARGUMENTS_ALLOWLIST` 10 → 9 檔）。
- **交接注意事項（給 Phase 3B）**：
  - 剩餘 5 個 `writer/` 超標檔：`writer/buffer.rs` (1420)、`writer/cjk_rules.rs` (845)、`writer/diff.rs` (1038，含待移除之 `LAST_INLINE_PERF` `thread_local!`)、`writer/paragraph_tree/mod.rs` (809) + `snapshot_diff.rs` (649)、`writer/wal.rs` (1216)。
  - **對齊點**：
    - `cjk_rules.rs`：`measure_single_paragraph`／`measure_text`／`compute_genko_grid` 後續可對接 `inline_text::ProjectedParagraph::visible_base_text`（Plain 模式下維持 `Cow::Borrowed` 零開銷）。
    - `paragraph_tree/`：`DocHash`、`byte_len`、`split_span` 必須維持永遠讀取 raw bytes；僅統計欄位（未來 Ruby 啟用並升版 `.index.tsv` `v2` 時）可選擇經 `inline_text` 投影計算可見字數／格數。
    - `diff.rs`：比對與高亮維持 raw-byte 座標對齊；未來啟用 Ruby 時可透過 `inline_text::ProjectedParagraph::visible_cluster_boundaries` 或 `runs()` 忽略標記範圍或將差異對應回 `raw_range`。

### Phase 3B Handoff Notes（已完成）
- **狀態**：`[x]` 完成（僅執行 Phase 3B；未動 Phase 4 的 `ime/` 或 `lexicon/`；未執行 `git commit`）。
- **變動檔案**：
  - **刪除舊單檔**：`writer/buffer.rs`、`writer/cjk_rules.rs`、`writer/diff.rs`、`writer/wal.rs`
  - **新拆子模組（全數 ≤ 590 總行，皆 ≤ 600 產品行）**：
    - `momoji/src/writer/buffer/`：`mod.rs` (464)、`history.rs` (298)、`edit.rs` (392)、`section.rs` (298)（`tests.rs` 補入 `use crate::writer::cjk_rules;`）
    - `momoji/src/writer/cjk_rules/`：`mod.rs` (29)、`roles.rs` (304)、`grapheme.rs` (140)、`word.rs` (187)、`metrics.rs` (271)（`tests.rs` 新增 `measure_projected_paragraph_matches_plain_and_excludes_ruby_markup`）
    - `momoji/src/writer/diff/`：`mod.rs` (121)、`tree.rs` (523)、`inline.rs` (225)、`cache.rs` (109)、`nav.rs` (142)（徹底移除 `LAST_INLINE_PERF` `thread_local!`，改由 `InlineDiffPerfStats` 顯式回傳；`tests.rs` 新增 `inline_diff_returns_explicit_stats_and_respects_projected_ruby_runs`）
    - `momoji/src/writer/paragraph_tree/`：`mod.rs` (126)、`hash.rs` (210)、`node.rs` (494)、`snapshot.rs` (71)、`snapshot_diff.rs` (590)、既有 `tree.rs` (360) 與 `stream.rs` (262)
    - `momoji/src/writer/wal/`：`mod.rs` (111)、`format.rs` (330)、`storage.rs` (287)、`replay.rs` (394)、`probe.rs` (169)（二進位契約 `MMJWAL01`/`MMJWAL02`、CRC32 與損毀尾端即停語意零更動；以 `WriteSlabFrameArgs` 與 `#[cfg(test)] AppendWalFrameArgs` 消除 2 處 `too_many_arguments`）
  - **接線與呼叫端更新**：`momoji/src/writer/mod.rs`（補齊 `measure_projected_paragraph`、`diff_paragraph_inline_with_stats`、`diff_projected_paragraph_inline`、`InlineDiffPerfStats` re-export）、`momoji/src/ui/writer_view/diff_marks.rs`（改呼 `get_or_compute_with_stats` ＋ `diff_paragraph_inline_with_stats`）、`momoji/src/writer/save_worker.rs`、`momoji/src/writer/drafts/recovery.rs`、`momoji/src/writer/drafts/tests.rs`、`momoji/src/writer/wal/tests.rs`
  - **門禁與文件**：`momoji/tests/repo_hygiene.rs`、`momoji/src/writer/AGENTS.md`、`docs/developer-map.md`、`docs/hardware/kobo-clara-bw-acceptance-matrix.md`、`docs/refactor-roadmap.md`
- **`inline_text` 接線與紅線確認**：
  - `cjk_rules/metrics.rs`：`measure_projected_paragraph`／`measure_single_paragraph`／`compute_genko_grid`／`measure_text` 皆透過 `inline_text::project_paragraph`（Plain 模式下為零配置 `Cow::Borrowed`）；`TextMetrics::utf8_bytes` 維持 raw `text.len()`。
  - `diff/inline.rs`：`diff_projected_paragraph_inline_with_stats`／`diff_paragraph_inline_with_stats` 透過 `project_paragraph` 收集可見字簇與原始位元組偏移（並在未來 Ruby 模式下避免跨越非連續 `base_range` 高亮標記位元組）。
  - `paragraph_tree/hash.rs` 與 `node.rs`：`DocHash`、`byte_len`、`content_hash`、`doc_hash_hi` 與 `\n` 分段完全不經 `inline_text`，嚴格對應正規化原稿 raw bytes；`.index.tsv`（`# momoji-draft-index-v1`）維持 `v1` 不升版。
- **棘輪更新（`momoji/tests/repo_hygiene.rs`）**：
  - Check 12 `DIRECT_WRITE_ALLOWLIST`（8 → 9 條）：以 `writer/wal/storage.rs`（4 needles，不含 `File::create(`）與 `writer/wal/probe.rs`（5 needles）取代原 `writer/wal.rs`。
  - Check 13 `LEGACY_MAX_LINES_MOMOJI`（23 → 17 檔）：移除全部 6 個 `writer/` 條目（`buffer.rs`、`cjk_rules.rs`、`diff.rs`、`paragraph_tree/mod.rs`、`paragraph_tree/snapshot_diff.rs`、`wal.rs`），`writer/` 徹底脫離歷史巨檔清單。
  - Check 14 `MAX_TOO_MANY_ARGUMENTS_MOMOJI`（13 → 11）：移除 `("writer/wal.rs", 2)`（allowlist 9 → 8 檔）。
  - Check 15 `STATE_FREE_TOP_MODULES`：納入 `"writer"`（`["kernel", "sys_util", "ui", "writer"]`），全區鎖定零 `thread_local!`／`static mut`／內部可變 `static`。
- **驗收結果**：
  - `cargo xtask verify`（`--fast`）：PASS（fmt、host & ARMv7 Clippy `-D warnings`、14/14 `arch_deps`、42/42 `repo_hygiene`、tree-ban）。
  - `cargo xtask verify --host`：PASS（45/45 Python packer tests、workspace tests 全過含 `momoji` lib 571 passed ＋ real-asset integration tests、7/7 simulator 35/35 frames golden match）。
- **交接注意事項（給 Phase 4）**：
  - `writer/` 全區已達成 ≤ 600 產品行且納入 Check 15；`LEGACY_MAX_LINES_MOMOJI` 剩餘 17 檔（`app/` 5、`bluetooth/` 4、`hardware.rs`、`ime/` 3 含 `homophone_notes.rs`、`input/watcher.rs`、`main.rs`、`render/font.rs`、`sys_util.rs`）。
  - Phase 4 可直接著手獨立 `lexicon/`（`ByteBacking` mmap）與拆解 `ime/controller.rs` (1119)、`ime/user_dict.rs` (943)，並移除 `ime/homophone_notes.rs` (848) 暫時鎖定。
  - `writer/wal/storage.rs` 的 `append_wal_frame` 與 `format.rs` 的 `encode_wal_header` 已收束為 `#[cfg(test)]` 僅供 `MMJWAL01` 舊格式測試 fixture 使用。

### Phase 4 Handoff Notes（已完成）
- **狀態**：`[x]` 完成（僅執行 Phase 4；未提前進行 Phase 5 `app/`／`main.rs` 大拆或實作字典查詢 UI；未執行 `git commit`）。
- **變動檔案**：
  - **刪除舊單檔**：`ime/controller.rs`、`ime/user_dict.rs`、`ime/homophone_notes.rs`、`ime/homophone_notes/tests.rs`
  - **拆分 `ime/` 子模組（全區產品行 ≤ 600）**：
    - `momoji/src/ime/controller/`：`mod.rs` (317 總行)、`pre_edit.rs` (416)、`convert.rs` (415)
    - `momoji/src/ime/user_dict/`：`mod.rs` (225)、`tsv.rs` (179)、`learning.rs` (595)、既有 `tests.rs` (584)
    - `momoji/src/ime/notes.rs` (18)：`CandidateNoteProvider` trait、`NoopNoteProvider` 預設實作
    - `momoji/src/ime/mod.rs` (19)、`momoji/src/ime/viterbi/mod.rs` (604 總行／≤ 600 產品行：`with_note_provider` 與 `pub(super) note_provider`)、`momoji/src/ime/viterbi/ranking.rs` (421：`resolve_candidate_note`)、`momoji/src/ime/tests/viterbi_dp.rs`
    - 保留 `momoji/src/ime/single_kanji.rs` 與 `momoji/src/ime/mozc_dict.rs`（`KDMD` v1／`KDCN` 契約與 `USER_DICT_POS_CHECKS` 零更動）
  - **新增獨立 Layer 3 模組 `momoji/src/lexicon/`（與 `ime` 雙向隔離，全區 ≤ 600 產品行）**：
    - `momoji/src/lib.rs`：註冊 `pub mod lexicon;`
    - `momoji/src/lexicon/mod.rs` (11)：re-export `lookup_homophone_note`、`lookup_homophone_note_with_comment`、`static_homophone_entries`、`CompositeLexicon`、`LexiconEntry`、`LexiconQuery`、`StaticHomophoneLexicon`、`SynonymGroup`、`LexiconStore`
    - `momoji/src/lexicon/model.rs` (132)：`LexiconEntry`、`SynonymGroup`、`LexiconQuery` trait、`StaticHomophoneLexicon`、`CompositeLexicon`
    - `momoji/src/lexicon/store.rs` (426) + `store/tests.rs` (312)：`MMLX` v1 唯讀 `ByteBacking` mmap 儲存引擎（32-byte header、sorted entry table、reading index、synonym group/member tables、UTF-8 string blob；`usize::try_from`＋`isize::MAX`＋checked 算術＋越界/壞 UTF-8 不 panic；`open_optional` 缺檔回 `Ok(None)`）
    - `momoji/src/lexicon/homophone/`：`mod.rs` (239)、`data_core.rs` (304)、`data_literary.rs` (328)、`tests.rs` (135)（完整遷入原 628 行表格內容與活用比對邏輯）
  - **選填資產註冊（不影響 `--check-assets` 與 `golden-manifest.txt`）**：
    - `momoji/src/assets/mod.rs`：新增 `LEXICON_SUBDIR`、`LEXICON_MAGIC` (`b"MMLX"`)、`LEXICON_VERSION` (`1`) 與 `AssetId::LexiconDict`（`assets/lexicon/momoji_lexicon.bin`，`required: false`，列於 `AssetId::ALL` 末位）
    - `xtask/src/sim/golden.rs`：`asset_fingerprint` 僅對 `required == true` 資產計算指紋，鎖定 `golden-manifest.txt`
  - **接線與呼叫端（透過 `app/` 注入 `lexicon` → `ime`）**：
    - `momoji/src/app/lexicon_adapter.rs` (41)：`LexiconNoteAdapter<L = StaticHomophoneLexicon>`（實作 `ime::CandidateNoteProvider`）、`default_ime_note_provider`、`build_ime_controller`
    - `momoji/src/app/mod.rs`、`momoji/src/app/keymap.rs`（註解路徑更新）、`momoji/src/app/tests/{mod,lexicon}.rs`（含 `real_mozc_cross_checks_every_static_homophone_entry` 遷入）
    - `momoji/src/main.rs` (952 總行／cap 949 產品行) 與 `xtask/src/sim/harness.rs` (1114 總行／cap 1114 產品行)：改呼 `momoji::app::build_ime_controller`；`validate_required_assets` 窮舉涵蓋 `AssetId::LexiconDict => {}`
  - **門禁與文件**：`momoji/tests/arch_deps.rs`、`momoji/tests/repo_hygiene.rs`、`momoji/src/lexicon/AGENTS.md`（新增）、`momoji/src/ime/AGENTS.md`、`docs/developer-map.md`、`docs/refactor-roadmap.md`
- **棘輪更新（`momoji/tests/repo_hygiene.rs`）與依賴邊界（`momoji/tests/arch_deps.rs`）**：
  - `TOP_LEVEL_MODULES` 13 → 14（新增 `"lexicon"`）：允許清單 `["kernel", "sys_util", "assets"]`；`app` 新增 `"lexicon"`；以單元測試明確鎖定 `ime -> lexicon` 與 `lexicon -> ime` 皆為禁止邊。
  - Check 13 `LEGACY_MAX_LINES_MOMOJI`（17 → 14 檔）：移除 `ime/controller.rs` (1119)、`ime/homophone_notes.rs` (848)、`ime/user_dict.rs` (943)；下修 `main.rs` 951 → 949；`LEGACY_MAX_LINES_XTASK` 下修 `sim/harness.rs` 1116 → 1114。
  - Check 15 `STATE_FREE_TOP_MODULES`：納入 `"lexicon"`（`["kernel", "sys_util", "ui", "writer", "lexicon"]`），全區僅允許唯讀 `OnceLock<T>`。
- **驗收結果**：
  - `cargo xtask verify`（`--fast`）：PASS（fmt、host & ARMv7 Clippy `-D warnings`、14/14 `arch_deps`、42/42 `repo_hygiene`、tree-ban）。
  - `cargo xtask verify --host`：PASS（45/45 Python packer tests、`momoji` lib 577 passed ＋全 real-asset integration tests、7/7 simulator 35/35 frames golden match）。
  - `cargo test -p xtask ime_eval`：PASS（5/5 passed）。
  - `cargo run --release -p xtask -- ime-eval`（600 句、17,606 字、4,845 文節，連跑 2 次結果完全一致，923–927 ms）：`sentence` `raw=84.03% (±0.80%)`、`practical=92.74% (±0.63%)`、`Top-5 oracle=95.97%`、`clause_top1=67.76%`、`clause_top5=89.49%`、總錯誤 1501 件（非表記ゆれ 677 件維持不變）；`clause_nopunct` `raw=82.70% (±0.88%)`、`practical=92.20% (±0.66%)`、`clause_top1=67.44%`、`clause_top5=89.13%`。（備註：先前留存於 `target/ime-eval/report.md` 的數據產生於 `2026-12-22 10:36` `1bca5b5`，早於同日下午 `f8931bc`–`4b4420e` 的 5 筆 IME 改動，導致與 `1bca5b5` 舊報表相差 1 筆 `kana_kanji_style`；本輪 Phase 4 未修改任何排序／計分權重。）
- **交接注意事項（給 Phase 5）**：
  - `ime/` 與 `lexicon/` 已全數脫離 `LEGACY_MAX_LINES_MOMOJI` 且 `lexicon/` 已納入 Check 15；`LEGACY_MAX_LINES_MOMOJI` 剩餘 14 檔（`app/` 5、`bluetooth/` 4、`hardware.rs`、`input/watcher.rs`、`main.rs`、`render/font.rs`、`sys_util.rs`）。
  - 未來 Phase 5 抽離 `runtime/` 時，可將 `main.rs` 中 `validate_required_assets` 與 `build_ime_controller` 接線移至 `runtime/preflight.rs` 與 composition root，並於日後實作字典查詢 UI 時直接透過 `CompositeLexicon::new(LexiconStore::open_optional(base_dir)?)` 注入 `LexiconNoteAdapter`。

### Phase 5A Handoff Notes（已完成）
- **狀態**：`[x]` 完成（僅執行 Phase 5A；未提前拆解 `app/` 內部子協調器或建立 `ModalSurface`；未執行 `git commit`）。
- **變動檔案與新子模組行數（總行數；全數 ≤ 600 產品行）**：
  - **刪除舊單檔／舊測試目錄**：`main/tests.rs`（移除 `main/`）、`sys_util.rs`、`hardware.rs`、`render/font.rs`、`input/watcher.rs`、`bluetooth/agent.rs`、`bluetooth/service.rs`、`bluetooth/mtk/adapter.rs`、`bluetooth/mtk/connect.rs`
  - **瘦身入口與新增 Layer 6 `momoji/src/runtime/`**（註冊於 `momoji/src/lib.rs` 與 `momoji/tests/arch_deps.rs`）：
    - `momoji/src/main.rs`：**180** 行（原 949 產品行；僅餘 CLI 分派 `--check-assets`／`--probe-wal`／`--probe-hw` 與 Composition Root）
    - `runtime/mod.rs` (200)、`preflight.rs` (143)、`event_loop.rs` (225)、`sleep.rs` (281)、`shutdown.rs` (111)、`probe.rs` (38)、`tests.rs`（遷入原 `main/tests.rs` 並新增 6 則主機生命週期測試：沖刷失敗中止休眠、正常休眠喚醒、低電量喚醒退碼 42、軟休眠喚醒／低電量、批次事件合併與低電量退碼 42、正常關閉退碼 0 與前光還原）、`runtime/AGENTS.md`（新增）
  - **拆解全部非 `app/` 歷史巨檔**：
    - `momoji/src/sys_util/`：`mod.rs` (54)、`atomic.rs` (70)、`env.rs` (112)、`lru.rs` (195)、`mmap.rs` (100)、`perf.rs` (26)、`time.rs` (404)
    - `momoji/src/hardware/`：`mod.rs` (378)、`detect.rs` (232)、`frontlight.rs` (435)、`lm3630a.rs` (171)、`power.rs` (52)（保留 LM3630A 安全上限與寫入順序；擴充 `HardwareBackend` 預設方法供 `runtime` 注入；`app/perf.rs` 改收 `&impl HardwareBackend`）
    - `momoji/src/render/font/`：`mod.rs` (282)、`cmap.rs` (175)、`kana.rs` (105)、`raster.rs` (251)
    - `momoji/src/input/watcher/`：`mod.rs` (204)、`keyboard_reader.rs` (293)、`registry.rs` (218)
    - `momoji/src/bluetooth/agent/`：`mod.rs` (202)、`broadcast.rs` (377)、`coordinator.rs` (514)、`dbus_iface.rs` (120)、`prompt.rs` (128)、`registration.rs` (183)
    - `momoji/src/bluetooth/service/`：`mod.rs` (340)、`control.rs` (113)、`worker.rs` (363)、`worker_commands.rs` (257)
    - `momoji/src/bluetooth/mtk/adapter/`：`mod.rs` (293)、`power.rs` (413)
    - `momoji/src/bluetooth/mtk/connect/`：`mod.rs` (492)、`flows.rs` (302)
  - **消除全部非 `app/` 之 `#[allow(clippy::too_many_arguments)]`**（改用明確參數結構）：
    - `display/`：`DrawGrayRequest`（含 `full_screen`／`region`）＋ `DisplayBackend::{width, height}`（同步更新 `app/display.rs`、`app/tests/display.rs`、`momoji/tests/app_replay.rs`、`xtask/src/sim/harness.rs`）
    - `render/canvas.rs`：`AlphaBitmapBlit`（更新 `render/canvas/tests.rs` 與 `render/font/mod.rs`）
    - `render/font/`：`TextStyle`、`VerticalGlyphSpec`（同步更新 `ui/` 全部呼叫端、`app/display.rs` 與 `render/font/tests.rs`）
    - `hardware/lm3630a.rs`：`Lm3630aChannelPaths`、`Lm3630aWriteSpec`
    - `input/watcher/keyboard_reader.rs`：`KeyboardReaderArgs`
    - `writer/drafts/recovery.rs`：`AppendSnapshotToWalArgs`（同步更新 `app/persistence.rs`）
  - **文件與守衛同步**：`momoji/tests/arch_deps.rs`、`momoji/tests/repo_hygiene.rs`、`AGENTS.md` (7805 bytes ≤ 8192)、`momoji/src/{runtime,input,bluetooth,ime}/AGENTS.md`、`docs/hardware/kobo-clara-bw.md`、`docs/environment.md`、`docs/developer-map.md`、`docs/refactor-roadmap.md`。
- **棘輪更新（`momoji/tests/repo_hygiene.rs`）與依賴邊界（`momoji/tests/arch_deps.rs`）**：
  - `arch_deps.rs`：`TOP_LEVEL_MODULES` 14 → 15（註冊 `"runtime"` 頂層編排層，禁止所有下層模組反向依賴 `runtime`）。
  - Check 6：`env_names_use_registry_and_are_documented` registry 路徑更新為 `momoji/src/sys_util/env.rs`。
  - Check 12 `DIRECT_WRITE_ALLOWLIST`（維持 9 條）：`sys_util.rs` → `sys_util/atomic.rs`、`main.rs` → `runtime/sleep.rs`、`hardware.rs` → `hardware/power.rs`。
  - Check 13 `LEGACY_MAX_LINES_MOMOJI`（14 → **5** 檔，移除 `main.rs` 與全部 8 個非 `app/` 巨檔；僅剩 `app/` 檔案）：
    - `app/display.rs`: 總 1088 / cap **1083**
    - `app/keyboard.rs`: 總 804 / cap **802**
    - `app/menu.rs`: 總 762 / cap **762**
    - `app/persistence.rs`: 總 1251 / cap **1247**
    - `app/workspace.rs`: 總 1436 / cap **1427**
  - Check 14 `MAX_TOO_MANY_ARGUMENTS_MOMOJI`（11 → **1**）：僅剩 `("app/mod.rs", 1)`。
- **驗收結果**：
  - `cargo xtask verify`（`--fast`）：PASS（fmt、host & ARMv7 Clippy `-D warnings`、14/14 `arch_deps`、42/42 `repo_hygiene`、tree-ban）。
  - `cargo xtask verify --host`：PASS（45/45 Python packer tests、`momoji` lib **593 passed**、`app_replay` 3/3、`arch_deps` 14/14、`fixture_loading` 1/1、`replay_validation` 4/4、`repo_hygiene` 42/42、`momoji-test-support` 19/19、`xtask` 16/16、7/7 simulator 35/35 frames golden match）。
- **交接注意事項（給 Phase 5B / 5C）**：
  - 所有非 `app/` 模組皆已 ≤ 600 產品行且零 `too_many_arguments`；Phase 5B 只需專注拆解上方剩餘 5 個 `app/` 檔（`display.rs`、`keyboard.rs`、`menu.rs`、`persistence.rs`、`workspace.rs`）與消除 `app/mod.rs` (1) 的 `too_many_arguments`。
  - `xtask/src/sim/harness.rs`（1109 行，cap 1114）與另外 2 個 `xtask` 巨檔依路線圖維持於 Phase 6 處理。
  - Phase 5C 實作 `app/surfaces/` 的 `ModalSurface` 時，務必保留 `OverlayMenu` 優先序高於 `RecoveryModal` 且首鍵 `CloseAndForward` 穿透給底層 `OutlineList`／`Editor` 的既有語意。

### Phase 5B Handoff Notes（已完成）
- **狀態**：`[x]` 完成（僅執行 Phase 5B；未提前實作 Phase 5C `ModalSurface` 或 Phase 6 門禁；未修改根 `AGENTS.md`，維持 7,805 / 8,192 bytes；未執行 `git commit`）。
- **變動檔案與新子模組行數（總行數；全數 ≤ 600 產品行）**：
  - **刪除舊單檔**：`app/workspace.rs`、`persistence.rs`、`display.rs`、`frame_prep.rs`、`keyboard.rs`、`menu.rs`
  - **`momoji/src/app/workspace/`**（全部欄位改私有，防分裂腦不變量收斂至 `open_or_reuse_clean_document`／`replace_or_add_clean_document`／`add_clean_document_from_tree`／`assign_document_to_pane`／`close_unreferenced_documents`；提供 `pane_and_doc_mut`／`active_pane_and_doc_mut` 互不衝突借用）：
    - `mod.rs` (588)、`document.rs` (385)、`coordinator.rs` (331)、`pane.rs` (207)、`sync.rs` (198)
  - **`momoji/src/app/persistence/`**（`PersistenceState` 欄位全私有，切分排程／完成／同步強制沖刷）：
    - `mod.rs` (404)、`flush.rs` (398)、`scheduler.rs` (362)、`async_done.rs` (184)
  - **`momoji/src/app/display/`**（`DisplayState` 欄位全私有，整併 `frame_prep.rs` 並獨立 `overlays.rs` 作為 5C 渲染接縫）：
    - `scene.rs` (524)、`flush.rs` (301)、`mod.rs` (283)、`frame_prep.rs` (163)、`overlays.rs` (95)
  - **`momoji/src/app/keyboard/`**（保留既有 `tests.rs`）：
    - `direct_edit.rs` (278)、`mod.rs` (217)、`commands.rs` (186)、`ime_bridge.rs` (152)、`tests.rs` (98)
  - **`momoji/src/app/menu/`**（`MenuOverlayState` 欄位全私有，抽出 `handle_pairing_modal_tap`／`handle_recovery_modal_tap`／`handle_outline_tap`／`handle_split_tap`）：
    - `touch.rs` (405)、`actions.rs` (332)、`mod.rs` (172)
  - **消除最後 1 處 `#[allow(clippy::too_many_arguments)]`**：
    - `momoji/src/app/mod.rs` 新增 `pub struct WriterAppDeps` 取代 `WriterApp::new` 的 9 個裸參數。
    - 同步更新 9 處呼叫點：`momoji/src/main.rs`、`momoji/tests/app_replay.rs`、`xtask/src/sim/harness.rs`、`momoji/src/runtime/tests.rs`、`momoji/src/app/tests/{mod,persistence,recovery,input_menu}.rs`。
  - **同步調整鄰近模組與測試**：`momoji/src/app/{outline,diff_mode,recovery,timers,keymap}.rs`、`momoji/src/app/tests/{display,input_menu,outline_diff,persistence,timers,workspace}.rs`（改用 `Workspace`／`MenuOverlayState` 封裝方法）。
  - **門禁與文件**：`momoji/tests/repo_hygiene.rs`、`momoji/src/app/AGENTS.md`、`docs/developer-map.md`、`docs/refactor-roadmap.md`。
- **棘輪更新（`momoji/tests/repo_hygiene.rs`）**：
  - Check 13 `LEGACY_MAX_LINES_MOMOJI`：5 → **0**（**正式歸零**，全 `momoji/src/` 100% 檔案 ≤ 600 產品行！）。
  - Check 14 `MAX_TOO_MANY_ARGUMENTS_MOMOJI` / `TOO_MANY_ARGUMENTS_ALLOWLIST`：1 → **0**（**正式歸零**，全 `momoji/src/` 非測試碼零 `clippy::too_many_arguments` 豁免！）。
  - Check 16 錯誤訊息路徑更新為 `app/display/frame_prep.rs`。
- **驗收結果**：
  - `cargo xtask verify`（`--fast`）：PASS（fmt、host & ARMv7 Clippy `-D warnings`、14/14 `arch_deps`、42/42 `repo_hygiene`、tree-ban）。
  - `cargo xtask verify --host`：PASS（45/45 Python packer tests、`momoji` lib **593 passed**、`app_replay` 3/3、`arch_deps` 14/14、`fixture_loading` 1/1、`replay_validation` 4/4、`repo_hygiene` 42/42、`momoji-test-support` 19/19、`xtask` 16/16、**7/7 simulator 35/35 frames golden match**）。
- **交接注意事項（給 Phase 5C `ModalSurface`）**：
  - Phase 5C `app/surfaces/` 可直接對接以下清潔切面：
    - 焦點優先序與純決策表：`momoji/src/app/keymap.rs`（`InputContext`、`resolve_key`）
    - 按鍵分派與 `OverlayMenu` 穿透關閉語意：`momoji/src/app/keyboard/mod.rs`（`handle_key_stroke_inner`、`dismiss_for_key`）、`momoji/src/app/keyboard/commands.rs`（`PairingCancel`、`Recovery*`）
    - 觸控模態處理：`momoji/src/app/menu/touch.rs`（`handle_pairing_modal_tap`、`handle_recovery_modal_tap`、`handle_outline_tap`、`handle_split_tap`）
    - 疊層繪製單一入口：`momoji/src/app/display/overlays.rs`（`render_overlays_and_flush`）
  - 務必維持 `PairingModal > OverlayMenu > RecoveryModal > OutlineList > Editor`，以及 `OverlayMenu` 首鍵 `CloseAndForward` 穿透至底層 `OutlineList`/`Editor` 的既有語意。
  - `xtask/src/sim/harness.rs` 與另外 2 個 `xtask` 巨檔依路線圖維持於 Phase 6 處理；根 `AGENTS.md`（7,805 / 8,192 bytes）亦留待 Phase 6 統一瘦身。

### Phase 5C Handoff Notes（待執行）
- **狀態**：`[ ]` 未開始
- **變動檔案**：（完成後填寫）
- **棘輪更新**：（完成後填寫）
- **交接注意事項**：（完成後填寫；確認 `ModalSurface` 完整保留 `OverlayMenu` `CloseAndForward` 行為）

### Phase 6 Handoff Notes（待執行）
- **狀態**：`[ ]` 未開始
- **變動檔案**：（完成後填寫）
- **棘輪更新**：（完成後填寫）
- **交接注意事項**：（完成後填寫）
