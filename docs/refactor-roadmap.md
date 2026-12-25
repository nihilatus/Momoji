# Momoji 架構重構路線圖（`refactor-roadmap.md`）— **COMPLETED**

> **狀態：`COMPLETED`（Phase 0–6 全數完成）**
> 本文件記錄已完成重構的架構決策、最終 6 層分層 DAG、Phase 0–6 完成總表與各階段精簡 Handoff Notes。
> 硬體／OS 事實以 [`docs/hardware/kobo-clara-bw.md`](hardware/kobo-clara-bw.md) 為唯一權威來源（SSOT）；模組邊界與長期護欄以 [`momoji/tests/arch_deps.rs`](../momoji/tests/arch_deps.rs) 與 [`momoji/tests/repo_hygiene.rs`](../momoji/tests/repo_hygiene.rs) 為準。

## 1. 已定案架構決策

1. **`assets/` 分層（純 Manifest ＋ Layer 6 窮舉驗證）**
   - Layer 1 `momoji/src/assets/mod.rs` 為純宣告式 Manifest（`AssetId`、相對路徑、必填／選填、魔數），不呼叫上層引擎。
   - Layer 6 `momoji/src/runtime/preflight.rs` 對 `AssetId::ALL` 窮舉 `match`，呼叫各引擎 strict loader 驗證。
2. **切斷 `bluetooth -> input`（`HidProbe` 下沉至 `kernel/`）**
   - Layer 0 `momoji/src/kernel/hid.rs` 定義 `SysfsKeyboardNode` 與唯讀 `HidProbe` trait。
   - `momoji/src/input/sysfs.rs` 維持唯一 SSOT 實作（`SysfsHidProbe`），由 `runtime/` 注入 `bluetooth`。
3. **Frame-Prep 分工（視窗收斂進 `writer/`、畫面組裝進 `app/`）**
   - `WriterViewport`、`BodyInsets` 與 `pre_materialize_visible_window` 歸入 `momoji/src/writer/viewport/`。
   - `momoji/src/app/display/frame_prep.rs` 組裝不可變 `PreparedPaneFrame` 交給純唯讀 `momoji/src/ui/writer_view/`。
4. **全域狀態、原稿雜湊與 Modal 語意不變量**
   - `STATE_FREE_TOP_MODULES`（9 模組：Layer 0、1、3、4 全區）嚴禁 `thread_local!`、`static mut` 與內部可變 `static`（僅放行唯讀單次初始化 `OnceLock<T>`）。
   - `DocHash` 與 `byte_len` 嚴格對應 raw bytes，不經 `momoji/src/writer/inline_text.rs`；`.index.tsv` 維持 v1，待未來正式啟用 Ruby 語法改變統計時才升版。
   - `momoji/src/app/surfaces/` 統一彈窗契約 `ActiveModal` / `ModalSurface` 區分 `Consumed` / `CloseOnly` / `CloseAndForward`，完整保留 `Pairing > OverlayMenu > Recovery` 優先序與 `OverlayMenu` 首鍵穿透。

## 2. 最終 6 層分層架構（15 頂層模組，單向 DAG）

```text
Layer 0  kernel/                               純領域值型別與核心 Trait（零 I/O、零依賴、零可變全域）
   ▲
Layer 1  sys_util/  +  assets/                 無狀態 OS/FAT32/mmap/LRU 基礎設施；純宣告式 AssetId Manifest
   ▲
Layer 2  display/, hardware/, input/, bluetooth/   硬體與系統 I/O 驅動（互不相依；bluetooth 經注入 HidProbe）
   ▲
Layer 3  config.rs, render/, writer/, ime/, lexicon/   獨立領域引擎（嚴禁互訪；全區零可變全域）
   ▲
Layer 4  ui/                                   純唯讀檢視層（禁止 &mut 業務/快取參考、零可變全域）
   ▲
Layer 5  app/                                  唯一編排層（子協調器 + surfaces/ + display/frame_prep.rs）
   ▲
Layer 6  runtime/  +  main.rs                  preflight、事件迴圈、休眠/退碼 0/42；main.rs 僅 CLI 分派與組裝
```

## 3. Phase 0–6 完成總表

| 階段 | 狀態 | 摘要 | 關鍵成果 |
| :--- | :---: | :--- | :--- |
| **Phase 0：先架護欄** | `[x]` | 強化 `tests/support/src/rust_lex.rs` 與 `momoji/tests/repo_hygiene.rs`（Checks 13–15） | 建立產品行數棘輪（基線 26 檔）、`too_many_arguments` 棘輪（14 處）與可變全域禁令 |
| **Phase 1：下沉 `kernel/` 與抽出 `assets/`** | `[x]` | 建立 Layer 0 `kernel/` 與 Layer 1 `assets/`，注入 `HidProbe` 與 `TextMeasurer` | 移除 6 條跨層依賴邊（含 `bluetooth -> input`、`writer -> ime`） |
| **Phase 2：淨化 `ui` 與 `sys_util`** | `[x]` | 移除 `PERF_BODY_RENDER`、遷入 `writer/viewport/`、建立 frame-prep、加 Check 16 | `MUTABLE_GLOBAL_STATE_ALLOWLIST` 歸零；切斷 `ui -> bluetooth` 與 `ui -> assets` |
| **Phase 3A：Ruby 前置與拆解 layout** | `[x]` | 新增 `writer/inline_text.rs`，整併排版與快取為 `writer/layout/` | `TOO_MANY_ARGUMENTS` 14 → 13；模擬器 7/7 全綠 |
| **Phase 3B：拆解 `writer/` 並接線投影層** | `[x]` | 拆解 buffer / cjk_rules / diff / paragraph_tree / wal；移除 `LAST_INLINE_PERF` | `writer/` 退出 legacy 清單並納入 Check 15；`TOO_MANY_ARGUMENTS` 13 → 11 |
| **Phase 4：獨立 `lexicon/` 與拆解 `ime/`** | `[x]` | 拆解 controller / user_dict；抽出獨立 `lexicon/`（`MMLX` v1 mmap）經 `app/lexicon_adapter.rs` 注入 | `ime` 與 `lexicon` 雙向隔離；`lexicon` 納入 Check 15；`ime-eval` 基準不退化 |
| **Phase 5A：抽離 `runtime/` 與拆解驅動巨檔** | `[x]` | 建立 Layer 6 `runtime/`、瘦身 `main.rs`（180 行）、拆解非 `app/` 巨檔 | `TOO_MANY_ARGUMENTS` 11 → 1；非 `app/` 全面低於 600 行 |
| **Phase 5B：拆解 `app/` 巨檔** | `[x]` | 拆解 workspace / persistence / display / keyboard / menu；導入 `WriterAppDeps` | `LEGACY_MAX_LINES_MOMOJI` 與 `MAX_TOO_MANY_ARGUMENTS_MOMOJI` 雙雙歸零 |
| **Phase 5C：統一彈窗 `app/surfaces/`** | `[x]` | 建立 `ActiveModal` / `ModalSurface` 統一契約與單點註冊；關鍵列舉加上 `#[deny(clippy::wildcard_enum_match_arm)]` | 嚴格保留 `Pairing > OverlayMenu > Recovery` 與 `CloseAndForward` 首鍵穿透 |
| **Phase 6：長期護欄、契約頭與文件瘦身** | `[x]` | Check 13 長期上限調整為 750 行（零例外）；Check 15 擴展為 9 模組；15 模組補齊 `//!` 契約頭；精簡根 `AGENTS.md` | 全套護欄定案、未來 Ruby 與字典接縫文件化 |

## 4. Handoff Notes

### Phase 0–5B（已完成，精簡摘要）
- **棘輪演進**：
  - Check 13 `LEGACY_MAX_LINES_MOMOJI`：26 檔 → 25（P2）→ 23（P3A）→ 17（P3B）→ 14（P4）→ 5（P5A）→ **0**（P5B）。
  - Check 14 `MAX_TOO_MANY_ARGUMENTS_MOMOJI`：14 → 13（P3A）→ 11（P3B）→ 1（P5A）→ **0**（P5B）。
  - Check 15 `MUTABLE_GLOBAL_STATE_ALLOWLIST`：1 → **0**（P2）；`STATE_FREE_TOP_MODULES`：3 → 4（P3B `+writer`）→ 5（P4 `+lexicon`）。
- **重點架構里程碑**：Layer 0 `momoji/src/kernel/`、Layer 1 `momoji/src/assets/`、Layer 3 `momoji/src/lexicon/`、Layer 6 `momoji/src/runtime/` 與封裝式 `momoji/src/app/` 子協調器全數落地，`momoji/src/main.rs` 瘦身至 180 行。

### Phase 5C Handoff Notes（已完成）
- **狀態**：`[x]` 完成。
- **變動檔案**：
  - 新增 `momoji/src/app/surfaces/{mod,pairing,overlay_menu,recovery,tests}.rs`：定義 `ActiveModal`、`ModalSurface`、`ModalKeyResult`（`Consumed` / `CloseOnly` / `CloseAndForward`）、`ModalTouchResult`（`Consumed` / `Closed` / `Outside`），集中優先序 `PRIORITY_ORDER` 與繪製序 `RENDER_ORDER`。
  - 接線更新 `momoji/src/app/{mod,keymap,timers}.rs`、`momoji/src/app/keyboard/{mod,commands}.rs`、`momoji/src/app/menu/{mod,touch,actions}.rs`、`momoji/src/app/workspace/mod.rs`、`momoji/src/app/display/{overlays,scene}.rs`。
- **編譯期窮舉防線**：對 `ActiveModal`、`InputContext`、`ModalKeyResult`、`ModalTouchResult`、`KeyDecision`、`AppCommand`、`WorkspaceMode`、`MenuTab`、`MenuTouchAction`、`PairingDialogAction`、`RecoveryDialogAction` 關鍵分派處加上 `#[deny(clippy::wildcard_enum_match_arm)]`。

### Phase 6 Handoff Notes（已完成）
- **狀態**：`[x]` 完成（整體重構路線圖結案）。
- **長期護欄定案（`momoji/tests/repo_hygiene.rs`）**：
  - Check 13：`MOMOJI_MAX_PRODUCT_LINES` 設為長期上限 **`750`** 產品行，`LEGACY_MAX_LINES_MOMOJI` 維持空陣列（零例外）；`xtask/src/` 維持現有上限（700 行 + 3 個 legacy 條目）。
  - Check 14：`MAX_TOO_MANY_ARGUMENTS_MOMOJI = 0`、`TOO_MANY_ARGUMENTS_ALLOWLIST = []`。
  - Check 15：`STATE_FREE_TOP_MODULES` 擴展並鎖定為 **9 個頂層模組**（`kernel`、`sys_util`、`assets`、`config`、`render`、`writer`、`ime`、`lexicon`、`ui`），全區僅允許唯讀 `OnceLock<T>`。
- **代碼即地圖與文件瘦身**：
  - 全部 15 個頂層模組根補齊統一 `//!` 契約頭（`Layer | 唯一職責 | 禁止事項 | 擴充接縫`）。
  - 精簡根 `AGENTS.md`（移除已由 CI 護欄機械強制執行的重複規則，完整保留硬體／ABI／FAT32／WAL／MTK Bluedroid／產品不變量）。
  - 更新 `momoji/src/app/AGENTS.md` 與 `docs/developer-map.md`（含未來「振假名 Ruby」與「離線詞意／同義詞字典」擴充接縫指引）。
