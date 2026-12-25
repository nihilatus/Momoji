# <ruby>百字帖<rp> (</rp><rt>Momoji</rt><rp>)</rp></ruby>

[English](../README.md) · [日本語](README.ja.md) · **繁體中文**

> 把封閉式 **Kobo Clara BW** 化身為**免手機、免 Wi-Fi、零分心的**純 Rust 日文電子紙 Writer Deck（Pomera 風格）。

> **目前版本：v0.13.0** — 透過 RNDIS SSH 即時監控釐清 Classic 藍牙鍵盤重連根因與 MTK 時序補強、IME 延遲 K-best A*／6 狀態片假名 OOV／羅馬字對齊與排序升級，以及統一 `--debug` 啟動鏈

> 截圖皆為本機模擬器以真實字型與辭典渲染（非實拍）。點縮圖在原處展開，點「原圖」看原始 PNG。

<table>
<tr>
<td align="center"><details><summary><img src="images/momoji-hero-outline.png" width="180" alt="Momoji 大綱模式畫面：左側大綱面板依章節階層列出標題，右側為直排原稿正文"><br>大綱模式</summary><img src="images/momoji-hero-outline.png" width="480" alt="Momoji 大綱模式（展開）"><br><a href="images/momoji-hero-outline.png">看原始 PNG</a></details></td>
<td align="center"><details><summary><img src="images/writer-vertical.png" width="180" alt="Momoji 直排原稿畫面"><br>直排原稿</summary><img src="images/writer-vertical.png" width="480" alt="Momoji 直排原稿（展開）"><br><a href="images/writer-vertical.png">看原始 PNG</a></details></td>
<td align="center"><details><summary><img src="images/ime-candidates.png" width="180" alt="Momoji 底欄選字列與同音語短註"><br>轉換選字</summary><img src="images/ime-candidates.png" width="480" alt="Momoji 轉換選字列（展開）"><br><a href="images/ime-candidates.png">看原始 PNG</a></details></td>
<td align="center"><details><summary><img src="images/menu-basic.png" width="180" alt="Momoji 設定選單基本頁"><br>設定選單</summary><img src="images/menu-basic.png" width="480" alt="Momoji 設定選單（展開）"><br><a href="images/menu-basic.png">看原始 PNG</a></details></td>
</tr>
<tr>
<td align="center"><details><summary><img src="images/menu-draft.png" width="180" alt="Momoji 設定選單原稿頁"><br>原稿分頁</summary><img src="images/menu-draft.png" width="480" alt="Momoji 原稿分頁（展開）"><br><a href="images/menu-draft.png">看原始 PNG</a></details></td>
<td align="center"><details><summary><img src="images/split-screen.png" width="180" alt="Momoji 分割螢幕雙原稿"><br>分割螢幕</summary><img src="images/split-screen.png" width="480" alt="Momoji 分割螢幕（展開）"><br><a href="images/split-screen.png">看原始 PNG</a></details></td>
<td align="center"><details><summary><img src="images/split-diff.png" width="180" alt="Momoji 差分比較（左唯讀 .bak、右現稿）"><br>差分比較</summary><img src="images/split-diff.png" width="480" alt="Momoji 差分比較（展開）"><br><a href="images/split-diff.png">看原始 PNG</a></details></td>
<td align="center"><details><summary><img src="images/recovery-dialog.png" width="180" alt="Momoji 啟動復舊確認對話框"><br>復舊確認</summary><img src="images/recovery-dialog.png" width="480" alt="Momoji 啟動復舊確認（展開）"><br><a href="images/recovery-dialog.png">看原始 PNG</a></details></td>
</tr>
</table>

## 這是什麼

Momoji 是直接在 Kobo 本機執行的單機日文寫作程式：接管前景、直寫電子紙、以實體藍牙鍵盤輸入，
把電子書閱讀器當作純寫作終端——不經手機中繼、不用網路、沒有書庫與通知干擾。
目標使用者是想用電子紙長篇寫作、但拒絕分心與連網依賴的人。

## 如何滿足發起人的需求

| 需求 | 作法 |
| :--- | :--- |
| 隨身即寫、零分心 | 本體＋藍牙鍵盤，啟動不到 0.5 秒，全程關閉 Wi-Fi |
| 日文輸入實用 | 離線 Mozc 約 150 萬詞，兩段式連文節轉換，不跳窗 |
| 長篇寫得下去 | 大綱／分割／差分工作區，直橫排、禁則、400 字原稿用紙換算 |
| 稿子不遺失 | 背景自動存檔、`.bak`／WAL、異常中斷後復舊確認 |

## 硬體與限制

- **實測機型：Kobo Clara BW N365**（韌體 4.46；MT8110 ARMv7、6 吋 300 PPI Carta 1300、1072×1448、438 MiB RAM，停 Nickel 後約 355 MiB 可用，無 swap）。其他機型未實測。
- 顯示與藍牙皆為 MTK 平台專用（`hwtcon` framebuffer、`com.kobo.mtk.bluedroid` D-Bus，非標準 BlueZ），換機型需重做後端。
- 僅支援實體藍牙鍵盤（US ANSI／JIS／Mac JIS）；硬體不支援 USB OTG 有線鍵盤。
- 前置需安裝 [NickelMenu](https://pgaskin.net/NickelMenu/)；原稿存於隱藏目錄 `.adds/momoji/`，不會被原生書庫掃描。

## 給開發者

- **開發與驗證環境：Linux（本機用 WSL2）；以下指令皆為 Bash。**
- 100% 純 Rust 靜態連結（runtime 僅 `libc`、`swash`、`unicode-segmentation`、`zbus`），目標 `armv7-unknown-linux-musleabihf`；正式建置經 `.cargo/config.toml` 固定 `-C target-cpu=cortex-a53`（N365 唯一實測機型，含 NEON/VFPv4），產物不可在 generic ARMv7 裝置執行。
- 改顯示／輸入／藍牙／前光／存檔前，先讀硬體 SSOT [docs/hardware/kobo-clara-bw.md](hardware/kobo-clara-bw.md) 與各模組 `AGENTS.md`。
- 模組地圖：[docs/developer-map.md](developer-map.md)
- 工具鏈由 `rust-toolchain.toml` 鎖定（使用 rustup 時會自動切換並安裝所需 components/targets）；ARMv7 交叉建置需 `arm-linux-musleabihf-gcc` 作為 linker（如 CI 的 cross 容器會自動偵測）。

```bash
cargo xtask verify                               # 預設僅 --fast：格式／Clippy／arch_deps 與 repo_hygiene／tree ban（不跑一般單元／workspace tests 與模擬器）
cargo run --release -p xtask -- prepare-assets   # 字型＋Mozc 辭典（需網路；執行 verify --host 或直接 cargo test --workspace 前必須先備妥，否則資產測試會依設計 panic）
cargo xtask verify --host                        # 完整主機驗證：--fast＋實資產 workspace 測試＋packer 測試＋實資產模擬器
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_LINKER=arm-linux-musleabihf-gcc \
  cargo build --release -p momoji --target armv7-unknown-linux-musleabihf
```

## 安裝（略述）

1. 依官方說明安裝 NickelMenu。
2. 從 GitHub Actions 的 `Build Momoji Standalone` 下載 Artifact：首次安裝、補齊必要資產或更新字典格式時用完整版 `momoji-release`；僅更新相容程式時用 `momoji-update`。
3. 更新前建議先透過 USB 備份 `.adds/momoji/drafts/`、`.adds/momoji/dict/user_dict.tsv`、`.adds/momoji/dict/learned_freq.tsv` 與 `.adds/momoji/dict/learned_bigram.tsv`。請覆蓋程式與資產，**不要刪除整個 `.adds/momoji/`、`dict/` 或 `drafts/`**。
4. 將 `.adds/momoji/` 與 `.adds/nm/momoji` 複製到 Kobo 對應路徑，安全退出 USB。
5. 在 Kobo 點 NickelMenu → **Momoji**，再由 `[ ☰ 設定 ] → [ 接続 ]` 配對藍牙鍵盤。

三份字型與兩份 Mozc 二進位辭典都是必要資產。若檔案缺失、無法讀取或格式不相容，NickelMenu 會顯示完整包與上述備份提示並留在 Kobo 原生系統，不會以空辭典或缺字字型降級啟動。

完整操作說明（快捷鍵、五分頁選單、復舊流程、自訂辭典、除錯）見 [docs/user-guide.md](user-guide.md)。

## 致謝

辭典 [Google Mozc](https://github.com/google/mozc) · 字型 Noto Serif JP／Noto Sans JP／Klee One（OFL 1.1）· 啟動整合 [NickelMenu](https://pgaskin.net/NickelMenu/)

特別感謝 AI 的協助，與我一起在語言構成的意義蜘蛛網中遊走。
