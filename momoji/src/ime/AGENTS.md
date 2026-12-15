# AGENTS.md — `momoji/src/ime` 日文輸入法規範

> 本模組為無 UI、無硬體依賴的離線日文輸入法核心（US/JIS 鍵位、ローマ字與小說符號捷徑、`mmap` Mozc 辭典、Lattice + Viterbi 兩段式連文節轉換、同音語短註、TSV 用戶與學習辭典）。

## 1. 二進位資產向下相容契約（`KDMD` v1 / `KDCN`）

- CI 產出的輕量更新包 `momoji-update` **不含字型與 Mozc 二進位辭典**。
- **嚴禁擅自更改** `momoji_mozc.bin`（`KDMD` v1）與 `momoji_conn.bin`（`KDCN`）的 magic header、binary 欄位佈局，或用戶辭典依賴的 Mozc POS ID（`1851` 一般名詞、`1921` 人名；同步見 `xtask/src/main.rs` 與 `ime/user_dict.rs`）。
- 若必須變更二進位格式，**必須遞增版本號並要求使用者重新下載完整 `momoji-release`**；否則僅更新執行檔的裝置會因 header 驗證失敗靜默退回 `EmptyKkcDictionary`，失去漢字轉換。

## 2. `ImePrefs` 單一來源（禁止重複快取）

- `japanese_mode`、`keyboard_layout`、`space_width_mode`、`vertical_arrow_mode` 統一由 `ime::ImePrefs` 定義，並收斂於 `AppConfig.ime` 單一持有。
- `JapaneseImeController` 對偏好設定保持無狀態，僅透過 `handle_key(..., &mut ImePrefs, ...)` 讀取與回寫切換結果。
- 所有設定異動一律經由 `WriterApp::update_config` 維護 dirty 追蹤（選單切回英數模式時須先 flush 未確定組字），**禁止在控制器或 UI 重複快取偏好欄位**。

## 3. 真字型＋Mozc `mmap` 整合測試陷阱

- `ime::tests::real_mozc_mmap_and_swash_font_integration` 會檢查 `target/momoji-assets/` 是否存在；若未先建置資產，該測試**不會失敗而是靜默跳過**。
- 修改 `ime/`、`render/font.rs` 或 `xtask/` 時，**必須先建置資產再執行測試**：
  ```bash
  cargo run --release -p xtask -- prepare-assets
  cargo test --workspace
  ```

## 4. 32-bit `mmap` 安全與手寫解析邊界

- `mozc_dict.rs` 的 `mmap` 與二進位偏移計算必須使用 `OwnedFd` / `NonNull`、`usize::try_from`（含 `isize::MAX` 邊界檢查）、`checked_add` / `checked_mul`，且每處 `unsafe` 必須附 `// SAFETY:` 註解。
- 用戶辭典與學習詞頻維持手寫 TSV 解析，不可引入 `serde`、`rusqlite` 等外部框架；持久化寫入統一經由 `sys_util.rs` 進行 FAT32 原子寫盤。
