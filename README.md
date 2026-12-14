# Momoji — Kobo Clara BW × 藍牙鍵盤 單機純 Rust 日文電子紙 Writer Deck

將封閉式 **Kobo Clara BW（韌體 4.46，6 吋 300 PPI Carta 1300）** 直接化身為**完全免手機、免 Wi-Fi、零分心**的日文小說與原稿寫作專用終端。只需攜帶 **Kobo 本體 ＋ 一把實體藍牙鍵盤**（硬體限制，絕對無法相容 USB-C OTG 鍵盤），即可獲得超越 **King Jim Pomera** 的純粹寫作體驗：

- **100% Kobo 本機純 Rust 靜態執行檔（免手機、免 Wi-Fi）**：
  - 透過 `mmap` 零拷貝直接載入內建的 **150 萬詞 Google Mozc 開源辭典＋品詞連接矩陣**，啟動時間 `< 0.5 秒`、常駐記憶體極低、全程關閉 Wi-Fi 極致省電。
  - 直接獨佔攔截 Linux `evdev` 藍牙／USB 鍵盤事件並於單次電子紙刷新前合併輸入佇列，長按方向鍵與 `Backspace` 放開即停、**零按鍵過衝**。
- **內建 MediaTek 藍牙管理分頁（`[ 接続 ]`）＋ 鍵盤自動重連**：
  - 透過 Kobo MTK 專用 D-Bus（`com.kobo.mtk.bluedroid`）直接在電子紙選單中開關藍牙、掃描周邊鍵盤、配對與自動重連（亦支援冷開機自動喚醒 MTK WMT 無線晶片並維持 Wi-Fi 關閉）。
  - 鍵盤休眠斷線再喚醒時自動透過 `uhid` 熱插拔重新接管，無須重開程式。
- **專為電子紙設計的「兩段式連文節轉換＋底欄整合選字列」**：
  - **打假名時**：零預測彈窗、不閃爍，僅行內顯示標記線。
  - **第 1 次 `Space`**：透過內建 `Lattice + Viterbi` 引擎於行內完成整句連文節轉換（注目文節粗黑線、其他文節細線）；按 `Enter` 或繼續打字即自動確定並學習個人詞頻。
  - **第 2 次 `Space` 或 `↓`**：底部 `76px` 狀態列變身為**單行選字列**（不遮擋正文），上方同步顯示 **Pomera 風格同音異義語用法短註**（如 `測る` 提示 `▸ 長さ・高さ・深さ・面積`），搭配雙區塊 Dirty-Rect 局部刷新。
- **純 Rust 300 PPI 日文排版與字型引擎（`swash`）**：
  - 內建三款開源日文字型（**明朝 `NotoSerifJP-VF`／ゴシック `NotoSansJP-VF`／教科書体 `KleeOne`**）與 **7 段電子紙筆畫粗細微調（OpenType Variable `wght` 軸）**。
  - 完整支援 **縦書き（由右至左、標點替換、長音破折號旋轉 90°、句讀點與小假名右上移、行頭禁則、2D 視覺游標）／横書き（含英文單字不拆字換行）**、**400 字原稿用紙枚數換算**、**兩段式刪除殘影延遲重排（Phantom Deletion Gap）**，以及小說符號捷徑（`--`→`――`、`...`→`……`、`[]`→`「」`、`{}`/`z[`→`『』`、`｜`＋`<< >>`→`《》`）。
- **本機隱藏目錄草稿庫與用戶辭典（`/mnt/onboard/.adds/momoji/`）**：
  - 天然不被 Kobo 原生書庫掃描成電子書，支援 **30 秒靜默自動存檔**（原子 `.tmp` 寫入＋`.bak` 備份）。
  - 接上電腦開啟顯示隱藏檔即可直接存取 `drafts/*.txt` 原稿與編輯 Mozc 相容 `dict/user_dict.tsv` 用戶辭典。

> 註：舊版「Android 手機 ＋ Kobo Wi-Fi 雙機架構」已完整封存於 Git Tag `v0.2-android-kdp`。

---

## Kobo 螢幕觸控五分頁設定選單（`[ ☰ 設定 ]`）

- **`[ 基本 ]`**：前光**明るさ**（亮度 0%–100%）、**色温度**（白光 ↔ 暖黃光）、**書字方向**（縦書き／横書き）、**画面の向き**（0° / 90° / 180° / 270°）。
- **`[ 文字 ]`**：即時示範句預覽、**文字サイズ**（`28px`–`72px`）、**文字の太さ**（`-2 極細`～`+4 極濃`）、**書体**（明朝／ゴシック／教科書体）。
- **`[ 入力 ]`**：`あ 日本語 / A 直接英数`、`US 配列 / JIS 配列`、空白鍵寬度（全角原稿／半角 MD）、縦書き変換中矢印動作、執筆モード（通常編集／集中打稿 `Ctrl+D`）。
- **`[ 原稿 ]`**：`＋ 新規原稿`、`今すぐ保存`、`辞書再読込`（即時重新載入 `dict/user_dict.tsv`）、本機原稿分頁清單。
- **`[ 接続 ]`**：藍牙電源開關、`周辺をスキャン`、目前作用中鍵盤名稱、已配對／附近藍牙裝置清單（點擊連線或斷線）。
- **底部共用操作**：`画面リフレッシュ`（強制 GC16 閃黑全刷清殘影）、`Koboに戻る`（兩段確認，存檔後乾淨重開機回到 Kobo；低電量保護則自動存檔並關機）。

Momoji 啟動後會接管寫作期間的前景，不會暫停後恢復 Nickel；需要回到 Kobo 或連接電腦傳檔時，請使用 `Koboに戻る`，程式會存檔並重開機。藍牙鍵盤在休眠前會先斷線以清除舊 UHID，喚醒後最多主動重連兩次；一般斷線最多主動重試一次，之後保留藍牙待命，等待鍵盤自行回連。低電量退出會由啟動器落盤記錄後關機。

---

## 實體鍵盤快捷鍵一覽（支援 US ANSI 與 JIS 日規／Mac JIS 鍵盤）

| 快捷鍵 | 功能 |
| :--- | :--- |
| `Ctrl + Space` / `Ctrl + ;` / `半角/全角` / `かな`・`英数` | 切換 **`[あ]` 日文ローマ字** ↔ **`[A]` 直接英數** |
| 第 1 次 `Space`（或 `変換`） | 行內連文節初段轉換（底欄維持安靜） |
| 第 2 次 `Space` / `↓` / `Tab` | 展開底欄選字列並切換候選詞（`1〜5` 數字直選） |
| `←` `→` / `Shift + ←` `Shift + →` | 切換注目文節 ／ 縮短或拉長當前文節範圍 |
| `Ctrl + U` / `F6`・`Ctrl + I` / `F7`・`Ctrl + K` / `F8`・`Ctrl + P` / `F9`・`F10` | ひらがな ／ 全角カタカナ ／ 半角ｶﾀｶﾅ ／ 英數轉換 |
| `Ctrl + Z` / `Ctrl + Y`（或 `Ctrl + Shift + Z`） | 復原（Undo）／ 重做（Redo） |
| `Alt + ↑ / ↓`（縦書き亦支援 `Alt + → / ←`） | 免反白直接搬移游標所在整段（或選取範圍段落） |
| `Ctrl + A` / `Ctrl + X` / `Ctrl + C` / `Ctrl + V` | 全選 ／ 剪下 ／ 複製 ／ 貼上（無選取時自動整段剪貼） |
| `Ctrl + D` | 切換 **集中打稿模式**（鎖定游標回頭與剪貼） |
| `Ctrl + N` / `Ctrl + S` | 新增原稿 ／ 立即存檔（平時每 30 秒靜默自動存檔） |
| `Ctrl + L` / `Ctrl + O` / `Ctrl + R` | 切換直橫排 ／ 循環 4 向螢幕旋轉 ／ 立即全刷清殘影 |

---

## 專案結構

```text
momoji/
├── Cargo.toml                # Rust Workspace (momoji + xtask)
├── .github/workflows/
│   └── build-kobo.yml        # GitHub Actions 雲端測試 + 編譯辭典字型 + ARMv7 靜態打包
├── xtask/                    # 離線資產建置工具（驗證下載日文字型 + 編譯 mmap Mozc 辭典）
└── momoji/                 # Kobo 原生單機 Writer Deck (Rust + swash + MTK BT)
    ├── scripts/              # NickelMenu 設定與免 Wi-Fi 啟動腳本
    └── src/
        ├── bluetooth/        # 平台抽象藍牙層 + MTK com.kobo.mtk.bluedroid D-Bus 後端
        ├── display/          # 純 Rust /dev/fb0 + MTK hwtcon 電子紙顯示後端
        ├── ime/              # Romaji、mmap Mozc 辭典、Viterbi、同音語短註、TSV 用戶辭典
        ├── render/           # Swash Variable Font 引擎、8-bit 灰階畫布、Dirty-Rect 規劃
        ├── ui/               # 直橫排原稿視圖、底欄選字列、五分頁選單、原生休眠畫面
        ├── writer/           # 原稿緩衝區、禁則與英文換行、PhantomDeletionGap、原子草稿庫
        ├── app.rs            # 單機狀態機、按鍵／觸控路由與 30 秒自動存檔
        ├── hardware.rs       # 前光亮度／色溫、電量監控與 Suspend-to-RAM
        ├── input.rs          # 觸控、電源鍵與藍牙／USB 鍵盤 evdev 熱插拔攔截
        └── main.rs           # 主事件迴圈（佇列合併零過衝、休眠喚醒與安全退出）
```

顯示直接使用 Linux `/dev/fb0` framebuffer 與 Kobo MTK `hwtcon` ioctl，由 Rust 實作；建置不需下載或編譯外部顯示函式庫，也不需設定 `FBINK_DIR`。CI 使用 `armv7-unknown-linux-musleabihf` Rust target 及其 musl linker 建置 Kobo 執行檔。

---

## 快速安裝與使用

1. **從 GitHub Actions 下載套件**：至 **Actions → Build Momoji Standalone**：
   - 首次安裝或更新字型／Mozc 辭典時，下載完整的 `momoji-release` Artifact。
   - 僅更新程式時，下載較小的 `momoji-update` Artifact；此包不含固定字型與辭典，解壓後覆蓋 Kobo 上的同名檔案即可，無須刪除既有資產。
2. **安裝或更新至 Kobo 根目錄**：
   - 先安裝 [NickelMenu](https://pgaskin.net/NickelMenu/)。
   - 完整安裝包：將 `.adds/momoji/`（含執行檔、字型與 Mozc 二進位辭典）與 `.adds/nm/momoji` 複製到 Kobo 對應位置。
   - 程式更新包：只覆蓋 `.adds/momoji/momoji`、`.adds/momoji/start_momoji.sh` 與 `.adds/nm/momoji`，保留裝置上的字型與辭典。
   - 複製完成後安全退出 USB。
3. **開始寫作**：
   - 點擊 Kobo 右下角 **NickelMenu → 啟動 Momoji**（免開 Wi-Fi，秒速進入原稿畫面）。
   - 點擊右下角 **`[ ☰ 設定 ]` → `[ 接続 ]`** 開啟藍牙並掃描連線你的藍牙鍵盤（之後啟動與休眠喚醒皆會自動重連）。
   - 若要備份原稿或編輯用戶辭典，接上電腦並存取 Kobo 的 `.adds/momoji/drafts/` 與 `.adds/momoji/dict/user_dict.tsv` 即可。

---

## 打包 LLM 閱讀上下文

在專案根目錄執行以下命令，將 Git 已追蹤的文字程式碼、設定與文件合併成 Markdown 分卷：

```sh
python pack_for_llm.py
```

一般分卷約在 8000 行換下一份，且不會讓單一分卷超過 10000 行；每個程式碼或文件會保留完整，不會從中間截斷。`Cargo.lock` 與 `THIRD_PARTY_NOTICES.md` 分別輸出成獨立的 Markdown 檔案：

- `target/llm-context-cargo-lock.md`
- `target/llm-context-third-party-notices.md`
- `target/llm-context-001.md`、`target/llm-context-002.md` 等一般分卷

二進位檔、非 UTF-8 檔案、符號連結及 `target/`、`vendor/` 等產物目錄會略過；未追蹤的新檔案不會納入。腳本本身與打包結果都已從 Git 追蹤中排除。分享前請先檢查輸出內容，確認不含憑證或私人資料。
