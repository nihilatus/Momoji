# Momoji

> 將封閉式 **Kobo Clara BW** 化身為**免手機、免 Wi-Fi、零分心**的純 Rust 日文電子紙 Writer Deck。

> **目前版本：v0.7.0** — 百萬字長篇架構與持久化引擎升級

https://github.com/nihilatus/Momoji

<!-- TODO: 建議放一張 Kobo Clara BW（顯示直排原稿＋底欄選字列）搭配實體藍牙鍵盤的實拍照
![Momoji 實機畫面](docs/images/momoji-hero.jpg)
-->

只需攜帶 **Kobo Clara BW 本體 ＋ 一把實體藍牙鍵盤**，即可在 6 吋 300 PPI Carta 1300 螢幕上獲得 **King Jim Pomera** 風格的純粹寫作體驗——按下啟動不到半秒進入原稿畫面，全程關閉 Wi-Fi，專心寫作。

---

## 核心特色

- **完全單機、極致省電**：100% Kobo 本機執行，無須手機中繼或網路連線，內建 150 萬詞離線日文辭典，啟動時間不到 0.5 秒、全程關閉 Wi-Fi。
- **專為電子紙打造的無干擾日文輸入**：
  - **打假名時**：零預測彈窗、不閃爍，僅於行內顯示標記線。
  - **第 1 次 `Space`**：行內直接完成整句連文節轉換（注目文節粗黑線、其他文節細線）；按 `Enter` 或繼續打字即確定並自動學習個人詞頻。
  - **第 2 次 `Space` 或 `↓`**：底部 `76px` 狀態列切換為**單行選字列**（不遮擋正文），上方同步顯示 **Pomera 風格同音異義語用法短註**（例如 `測る` 提示 `▸ 長さ・高さ・深さ・面積`）。
- **原生直橫排與小說原稿排版**：
  - 完整支援 **縦書き**（由右至左、標點替換、長音與破折號旋轉 90°、句讀點與小假名右上移、行頭禁則、2D 視覺游標）與 **横書き**（英文單字不拆字換行）。
  - 內建 **400 字原稿用紙枚數換算**、三款開源日文字型（**明朝／ゴシック／教科書体**）與 **7 段電子紙筆畫粗細微調**。
  - 支援小說常用符號捷徑：`--`→`――`、`...`→`……`、`[]`→`「」`、`{}` 或 `z[`→`『』`、`｜`＋`<< >>`→`《》`。
- **機內藍牙管理與自動重連**：直接在電子紙觸控選單中開關藍牙、掃描與配對鍵盤；冷開機自動喚醒無線晶片並維持 Wi-Fi 關閉，鍵盤休眠後再喚醒會自動重新接管，無須重開程式。
- **隱藏目錄草稿庫與靜默自動存檔**：所有原稿存放於 `/mnt/onboard/.adds/momoji/`，不會被 Kobo 原生書庫掃描成電子書；每 30 秒靜默原子存檔（`.tmp` 寫入＋`.bak` 備份），接上電腦顯示隱藏檔即可直接讀寫原稿與用戶辭典。

---

## 相容性與硬體限制

| 項目 | 規格與說明 |
| :--- | :--- |
| **實測機型** | **Kobo Clara BW**（韌體 4.46，6 吋 300 PPI Carta 1300） |
| **其他 Kobo 機型** | 未實測（顯示與藍牙後端皆針對 MTK 平台實作，請勿直接套用於不同硬體架構） |
| **鍵盤連線** | **僅支援實體藍牙鍵盤**（受限於硬體，絕對無法相容 USB-C OTG 有線鍵盤） |
| **支援鍵盤配列** | US ANSI、JIS 日規、Mac JIS |
| **前置需求** | 需先安裝 [NickelMenu](https://pgaskin.net/NickelMenu/) |

---

## 快速安裝與第一次上手

1. **安裝 NickelMenu**：先依官方說明在 Kobo 上安裝 [NickelMenu](https://pgaskin.net/NickelMenu/)。
2. **下載建置套件**：前往本專案的 **Actions → Build Momoji Standalone**（需登入 GitHub 帳號才能下載 Artifact）：
   - **首次安裝**（或更新字型／Mozc 辭典）：下載完整的 **`momoji-release`**。
   - **僅更新程式**：下載較小的 **`momoji-update`**（不含固定字型與辭典，直接覆蓋既有檔案即可，無須刪除原本的資產）。
3. **複製檔案至 Kobo 根目錄**：
   - **完整安裝包**：將 `.adds/momoji/`（含執行檔、字型與 Mozc 二進位辭典）與 `.adds/nm/momoji` 複製到 Kobo 對應路徑。
   - **程式更新包**：僅覆蓋 `.adds/momoji/momoji`、`.adds/momoji/start_momoji.sh`、`.adds/momoji/debug_momoji.sh` 與 `.adds/nm/momoji`，保留裝置上既有的字型與辭典。
   - 複製完成後**安全退出 USB**。
4. **啟動並連線鍵盤**：
   - 點擊 Kobo 右下角 **NickelMenu → 啟動 Momoji**（免開 Wi-Fi，秒速進入原稿畫面）。
   - 點擊右下角 **`[ ☰ 設定 ]` → `[ 接続 ]`** 開啟藍牙，掃描並點擊你的藍牙鍵盤完成配對（之後每次啟動與休眠喚醒都會自動重連）。
5. **取出原稿與編輯辭典**：
   - 透過設定內的 `Koboに戻る` 回到 Kobo 後再接上電腦，開啟系統的「顯示隱藏檔案」，即可直接存取 `.adds/momoji/drafts/*.txt` 與 `.adds/momoji/dict/user_dict.tsv`。

---

## 使用指南

> [!IMPORTANT]
> **運作模式與進出機制**
> - **獨立接管前景**：Momoji 啟動後不會暫停再恢復 Nickel；需要回到 Kobo 書庫或連接電腦傳檔時，請使用設定底部的 **`Koboに戻る`**（兩段確認後會自動存檔並乾淨重開機）。
> - **藍牙休眠與重連**：進入休眠前會先主動斷線以清除舊 UHID；喚醒後最多主動重連 2 次。一般意外斷線會主動重試 1 次，之後保留藍牙待命，等待鍵盤自行回連。
> - **低電量保護**：電量過低時會自動存檔，由啟動器寫入狀態紀錄後安全關機。

### 觸控五分頁設定選單（`[ ☰ 設定 ]`）

| 分頁 | 可調整項目 |
| :--- | :--- |
| **`[ 基本 ]`** | 前光**明るさ**（0%–100%）、**色温度**（白光 ↔ 暖黃光）、**書字方向**（縦書き／横書き）、**画面の向き**（0° / 90° / 180° / 270°） |
| **`[ 文字 ]`** | 即時示範句預覽、**文字サイズ**（`28px`–`72px`）、**文字の太さ**（`-2 極細`～`+4 極濃`）、**書体**（明朝／ゴシック／教科書体） |
| **`[ 入力 ]`** | `あ 日本語 / A 直接英数`、`US 配列 / JIS 配列`、空白鍵寬度（全角原稿／半角 MD）、縦書き変換中矢印動作、執筆モード（通常編集／集中打稿 `Ctrl+D`） |
| **`[ 原稿 ]`** | `＋ 新規原稿`、`今すぐ保存`、`辞書再読込`（即時重載 `dict/user_dict.tsv`）、本機原稿分頁清單 |
| **`[ 接続 ]`** | 藍牙電源開關、`周辺をスキャン`、目前作用中鍵盤名稱、已配對／附近藍牙裝置清單（點擊連線或斷線） |
| **底部共用操作** | `画面リフレッシュ`（強制 GC16 閃黑全刷清殘影）、`Koboに戻る`（兩段確認，存檔後乾淨重開機回到 Kobo） |

### 實體鍵盤快捷鍵一覽

支援 US ANSI、JIS 日規與 Mac JIS 鍵盤：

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

### 自訂用戶辭典（`user_dict.tsv`）

可直接在 `.adds/momoji/dict/user_dict.tsv` 新增角色名或專有名詞（採 Mozc 相容 Tab 分隔格式，UTF-8 編碼）。修改完畢後於選單點選 **`[ 原稿 ]` → `辞書再読込`** 即可生效：

```tsv
ももじ	Momoji	固有名詞	電子紙寫作終端
あまみや	雨宮	人名
せとないかい	瀬戸内海	地名
```

---

## 技術架構與建置說明

- **零外部 C 依賴的純 Rust 顯示層**：直接透過 Linux `/dev/fb0` framebuffer 與 Kobo MTK `hwtcon` ioctl 驅動電子紙，搭配雙區塊 Dirty-Rect 局部刷新與兩段式刪除殘影延遲重排（Phantom Deletion Gap）。
- **零過衝輸入處理**：獨佔攔截 Linux `evdev` 藍牙鍵盤事件，並於單次電子紙刷新前合併輸入佇列，長按方向鍵與 `Backspace` 放開即停。
- **低記憶體離線日文 IME**：透過 `mmap` 零拷貝載入內建的 150 萬詞 Google Mozc 辭典與品詞連接矩陣，結合 `Lattice + Viterbi` 連文節轉換引擎。
- **高解析度字型渲染**：使用純 Rust `swash` 引擎渲染 OpenType Variable Font（`NotoSerifJP-VF`、`NotoSansJP-VF`、`KleeOne`），即時調整 `wght` 軸筆畫粗細。
- **MTK 藍牙與底層硬體控制**：透過 Kobo MTK 專用 D-Bus（`com.kobo.mtk.bluedroid`）管理藍牙、冷開機喚醒 MTK WMT 晶片並支援 `uhid` 熱插拔；同時整合 `LM3630A` 前光亮度／色溫控制、電量監控與 Suspend-to-RAM 休眠。
- **交叉編譯環境**：CI 使用 `armv7-unknown-linux-musleabihf` Rust target 與 musl linker 編譯 Kobo 靜態執行檔。

<details>
<summary>展開專案目錄結構</summary>

```text
momoji/
├── AGENTS.md                 # AI 開發護欄、硬體實測紅線與架構標準
├── Cargo.toml                # Rust Workspace (momoji + xtask + tests/support)
├── .github/workflows/
│   └── build-kobo.yml        # GitHub Actions 雲端測試 + 編譯辭典字型 + ARMv7 靜態打包
├── docs/hardware/
│   └── kobo-clara-bw.md      # Kobo Clara BW 實機硬體與系統規格基準
├── tests/                    # 共享測試支援與重放資料（support crate、replay fixtures 與驗證腳本）
├── xtask/                    # 離線資產建置工具（驗證下載日文字型 + 編譯 mmap Mozc 辭典）
└── momoji/                   # Kobo 原生單機 Writer Deck (Rust + swash + MTK BT)
    ├── scripts/              # NickelMenu 設定與免 Wi-Fi 啟動腳本
    └── src/
        ├── app/              # 單機狀態機、按鍵／觸控路由與 30 秒自動存檔
        ├── bluetooth/        # 平台抽象藍牙層 + MTK com.kobo.mtk.bluedroid D-Bus 後端
        ├── display/          # 純 Rust /dev/fb0 + MTK hwtcon 電子紙顯示後端
        ├── ime/              # Romaji、mmap Mozc 辭典、Viterbi、同音語短註、TSV 用戶辭典
        ├── input/            # 觸控、電源鍵與藍牙 uhid 鍵盤 evdev 熱插拔攔截
        ├── render/           # Swash Variable Font 引擎、8-bit 灰階畫布、Dirty-Rect 規劃
        ├── ui/               # 直橫排原稿視圖、底欄選字列、五分頁選單、原生休眠畫面
        ├── writer/           # 原稿緩衝區、禁則與英文換行、PhantomDeletionGap、原子草稿庫
        ├── config.rs         # momoji.conf 設定解析與 FAT32 原子存檔
        ├── hardware.rs       # LM3630A 前光亮度／色溫、電量監控與 Suspend-to-RAM
        ├── lib.rs            # library crate 入口（模組公開介面，供 xtask 與整合測試使用）
        ├── main.rs           # 主事件迴圈（佇列合併零過衝、休眠喚醒與安全退出）
        └── sys_util.rs       # 跨模組共用工具（FAT32 原子寫入、同步與布林解析等純核心模組）
```

</details>

---

## 致謝

- **辭典資料**：[Google Mozc](https://github.com/google/mozc) 開源日文辭典與連接矩陣
- **內建字型**：Noto Serif JP、Noto Sans JP、Klee One（SIL Open Font License 1.1）
- **啟動整合**：[NickelMenu](https://pgaskin.net/NickelMenu/)
