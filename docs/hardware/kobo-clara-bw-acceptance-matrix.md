# Kobo Clara BW 實機驗收矩陣

> 本文件是維護者執行實機驗收的程序，不是硬體規格，也不是一次性的測試紀錄。
> 硬體與 OS 事實以 [Kobo Clara BW Hardware & OS Ground-Truth Spec](kobo-clara-bw.md) 為唯一權威；一般操作以 [使用指南](../user-guide.md) 與 [速查手冊](../quick-reference.md) 為準。
> 適用機型為 Kobo Clara BW N365、韌體 4.46。其他機型或韌體的結果不得直接視為本矩陣通過。

## 1. 通過規則

### 1.1 執行時機

| 標記 | 意義 |
| --- | --- |
| **每次發版** | release 前必須執行的阻擋項目。 |
| **相關變更** | 修改該子系統、launcher、資產或打包流程時為阻擋項目；其他發版可依風險抽測。 |
| **重大發版** | 儲存格式、電源、藍牙或顯示有重大變更，以及正式 minor release 前執行。 |
| **條件具備時** | 需要低電量、特定鍵盤或故障環境；條件不存在時記為 `BLOCKED` 或 `N/A`，並寫明原因。 |

### 1.2 風險標記

| 標記 | 意義 |
| --- | --- |
| `RO` | 唯讀觀察。 |
| `UI` | 透過正常 UI 操作，只使用驗收專用原稿。 |
| `WRITE` | 會寫入測試目錄或產生日誌。 |
| `DESTRUCTIVE` | 包含異常終止、故障 fixture 或未保存退出；必須先完整備份。 |
| `CONDITIONAL` | 需要特定硬體或環境條件。 |

### 1.3 結果判定

每個案例只能記為：

- `PASS`：所有預期結果與內容比對均成立，且證據已保存。
- `FAIL`：任一預期結果不成立；必須建立或關聯 issue。
- `BLOCKED`：無法完成前置條件或執行步驟，不能視為通過。
- `N/A`：此案例確實不適用，必須說明理由。修改到對應子系統時，不得用 `N/A` 繞過驗收。

以下情況一律阻擋發版：

1. 原稿內容與預期不符、串稿、靜默截斷或未保存卻顯示已保存。
2. 原稿保存失敗時仍進入休眠，或第一次退出確認就丟棄未保存內容。
3. 前光超過硬體 SSOT 的通道上限或總電流限制。
4. 正常離開無法回到 Kobo、低電量流程未走指定退出協議，或出現可重現 crash。
5. 相關子系統的實機案例為 `FAIL` 或尚未解除的 `BLOCKED`。

Host 的 `cargo xtask verify --host`／CI `--ci` 與實機驗收是兩道不同門禁；任何一方通過都不能取代另一方。

## 2. 安全準備與固定環境

### 2.1 執行前

1. 優先使用專用測試機。否則先回到 Kobo，透過 USB 備份整個 `.adds/momoji/`，至少確認 `drafts/`、`dict/`、`momoji.conf` 與現行日誌均已另存。
2. 所有測試檔名使用 `accept-` 前綴；不得使用唯一一份真實原稿。
3. 除低電量案例外，從電量充足且可隨時接上電源的狀態開始。
4. 每個案例從 Kobo 主畫面、沒有 Momoji 執行中的狀態開始，除非步驟明確要求連續操作。不要同時啟動一般模式與 Debug 模式。
5. 復舊案例一次只放置一個候選 fixture，避免多個對話框互相掩蓋結果。
6. 會改動 fixture 的案例結束後，先保存證據，再還原該案例的初始狀態。
7. 需要異常終止時，必須使用預先準備、只針對測試實例的裝置端維護機制。若無法保證不誤殺其他 process，案例記為 `BLOCKED`，不得改用正常退出冒充異常中斷。

### 2.2 每輪紀錄

```text
日期／測試者：
Momoji tag／commit：
momoji binary SHA-256：
資產指紋：
安裝方式：完整包／更新包／回滾包
裝置與韌體：
鍵盤型號、配列與連線技術：
起始電量／是否充電：
測試範圍：Release smoke／完整驗收／專項回歸
維護通道與故障注入方式：
```

二進位與資產雜湊在 Host 複製到裝置前計算。資產指紋使用該 build 對應的 `tests/replay/golden-manifest.txt` 之 `asset_fingerprint`；若該次 build 未使用 golden 資產，記為 `N/A` 並說明原因。

### 2.3 日誌與隱私

| 證據 | 位置與注意事項 |
| --- | --- |
| 硬體探針 | `.adds/momoji/probe.log`。 |
| 一般日誌 | 執行中為 `/tmp/momoji.log`；launcher 離開時保存尾部至 `.adds/momoji/momoji.log`，前一份為 `momoji.log.prev`。下一次退出可能輪替，失敗後應先複製。 |
| Debug 黑盒子 | `.adds/momoji/crash_repro.log`；每 15 秒心跳與 `sync` 會影響效能觀察，不作為乾淨效能基線。 |
| WAL probe | 依 `ENV-05` 的隔離路徑保存；不可只看 process exit code。 |
| 畫面證據 | 照片或截圖需能辨識方向、對話框與錯誤文案；不得以 simulator 圖代替實機結果。 |
| 封存快照 | repo 內 `docs/hardware/logs/` 保存原始快照與索引；事實仍以[硬體 SSOT](kobo-clara-bw.md) 為準。 |

公開回報前先遮罩 MAC、裝置識別資訊、私人鍵盤名稱與真實原稿內容。優先提交 `accept-` fixture 的複本，而非使用者文件。

## 3. 工具行為與標準 fixture

### 3.1 現有工具

| 工具 | 驗收時的正確用途 |
| --- | --- |
| NickelMenu → `Momoji` | 正常啟動路徑；會停止 Nickel、關閉 Wi-Fi，離開時依退出碼重開機或關機。 |
| NickelMenu → `Momoji Debug` | 長時間與 crash 診斷；預設離開後重開機，RC 42 時關機。 |
| NickelMenu → `硬體與鍵盤 Probe` | 執行 `--probe-hw` 並寫入 `probe.log`；這是唯讀探針，不會停止 Nickel。 |
| `momoji --probe-wal` | **會寫入的 I/O benchmark**，不是 WAL 狀態檢視器。只可在 `ENV-05` 的隔離 `MOMOJI_HOME` 使用。 |

### 3.2 路徑與文字格式

以下以：

```text
M = /mnt/onboard/.adds/momoji
D = /mnt/onboard/.adds/momoji/drafts
```

作為文件縮寫，不假設裝置 shell 已設定同名環境變數。Host 準備的文字 fixture 一律使用 UTF-8、無 BOM、Unix LF。每個內容比對都要包含最後的哨兵行與結尾換行，不可只比較標題或字數。

### 3.3 小稿與 Unicode 稿

`accept-small.txt` 初始內容：

```text
正式版です。
ACCEPT-BASE
```

`accept-unicode.txt` 初始內容：

```text
が か が
𠮷野家 吉野家
家族👨‍👩‍👧‍👦
ACCEPT-UNICODE-END
```

Unicode 案例以 grapheme cluster 的視覺結果與保存後文字比對為準，不自行假設每個字的 UTF-8 byte 數。

### 3.4 大稿

`accept-large.txt` 必須大於 `momoji/src/writer/wal/mod.rs` 的 `WAL_MIN_FILE_BYTES`，並含多個 Markdown 章節及唯一結尾：

```text
# 第一章
...固定內容...

# 第二章
...固定內容...

ACCEPT-LARGE-BASE-END
```

不要只靠檔名宣稱走了 WAL。必須在背景保存後觀察 `D/.wal/accept-large.txt.wal`，或保存相對應的 WAL append／復原日誌作為路徑證據。

### 3.5 復舊 fixture

透過 USB 在 Momoji 未執行時準備，安全退出後再啟動：

| 案例 | 正式檔 | 其他檔案 |
| --- | --- | --- |
| `.tmp` 衝突 | `accept-tmp.txt`：`正式版です。\nACCEPT-MAIN\n` | `accept-tmp.txt.tmp`：`復旧版です。\nACCEPT-RECOVERY\n` |
| 相同 `.tmp` | `accept-same.txt`：`同一内容です。\n` | `accept-same.txt.tmp`：與正式檔逐 byte 相同 |
| 備份復原 | 不存在 `accept-bak.txt` | `accept-bak.txt.bak`：`備份復原版です。\nACCEPT-BAK\n` |
| 刻意空白稿 | `accept-empty.txt`：長度 0 | `accept-empty.txt.bak`：`古い原稿です。\n` |
| 損毀 WAL | `accept-corrupt.txt`：`外部正式版です。\nACCEPT-CORRUPT-MAIN\n` | `D/.wal/accept-corrupt.txt.wal`：大於 52 bytes 的固定無效資料 |

`REC-05` 的無效 WAL 只測試「無效資料的隔離」，不可宣稱涵蓋有效 WAL frame replay；有效 replay 由 `REC-06` 驗證。

## 4. 環境、安裝與診斷

### ENV-01 — 硬體 Probe 與 SSOT 對照

**時機：每次發版。風險：`RO`／`WRITE`（只寫報告）。**

1. 在 Kobo 主畫面執行 NickelMenu → `硬體與鍵盤 Probe`。
2. 保存 `probe.log`，對照硬體 SSOT 的 framebuffer、`hwtcon`、LM3630A、電池與固定輸入節點。
3. 若鍵盤已連線，另確認動態 `uhid`／`evdev` 節點；未連線時記錄為環境資訊，不視為失敗。

**預期：** 探針正常結束、Nickel 未被停止；關鍵節點與數值符合 SSOT，沒有意外 fallback 或不存在的裝置被當成可用。

**證據：** `probe.log`、鍵盤連線狀態。

### ENV-02 — 完整包首次安裝與正常離開

**時機：每次發版。風險：`UI`／`WRITE`。**

1. 在沒有舊 Momoji 資產的隔離測試環境安裝完整 `momoji-release`，安全退出 USB。
2. 由 NickelMenu 正常啟動，輸入假名、轉換並確定，保存 `accept-install.txt`。
3. 由 `Koboに戻る` 的兩段確認離開。
4. 重開機後保存日誌並比對測試原稿。

**預期：** preflight 驗證三份字型與兩份 Mozc 資產成功後才停止 Nickel；正式載入沒有缺資產警告或 fallback；原稿內容正確；裝置乾淨重開機回 Kobo，日誌有正常退出原因及 launcher `rc=0`。

**證據：** 安裝包清單、啟動與退出日誌、原稿雜湊。

### ENV-03 — 更新包保留使用者資料與資產

**時機：每次發版。風險：`UI`／`WRITE`。**

1. 先建立測試原稿、非預設設定、`dict/user_dict.tsv` 及學習字頻 `dict/learned_freq.tsv` 與 `dict/learned_bigram.tsv`，記錄 `drafts/`、`dict/`、`momoji.conf`、`assets/` 的雜湊。
2. 僅覆蓋 `momoji-update` 所含檔案，安全退出 USB；在**尚未重新啟動 Momoji 前**再次比對。
3. 啟動後確認原稿、設定、自訂辭典與真實 Mozc 轉換仍可用。

**預期：** 啟動前，更新包未包含的使用者資料與資產逐 byte 不變；啟動後功能正常。啟動造成的正常 `last_draft_id` 等設定更新應另列，不得與更新包覆寫混為一談。

**證據：** 更新前後雜湊清單、安裝檔案清單、功能結果。

### ENV-03A — 必要資產異常時留在 Nickel

**時機：每次發版；preflight、launcher、字型或辭典格式變更必測。風險：`UI`。**

1. 在專用測試機先備份並記錄 `drafts/`、`dict/user_dict.tsv`、`dict/learned_freq.tsv`、`dict/learned_bigram.tsv` 的雜湊；分別隔離一份必要字型、`momoji_mozc.bin`、`momoji_conn.bin`，另準備一個 KDMD 版本不相容的測試辭典，一次只套用一種異常。
2. 記錄 Nickel PID、Wi-Fi 狀態與開機時間，透過 NickelMenu 分別點 `Momoji` 與 `Momoji Debug`。
3. 確認錯誤窗要求安裝完整 `momoji-release`，並列出上述四項備份路徑；關閉錯誤窗後仍在 Kobo 原生系統。
4. 確認 Nickel PID 未消失、Wi-Fi 狀態未變、沒有 framebuffer 接管或重開機，四項使用者資料與其餘未隔離檔案逐 byte 不變；`/tmp/momoji.log` 有對應 preflight 錯誤。
5. 以完整 `momoji-release` 補齊資產，安全退出 USB，再確認 `Momoji` 可正常啟動且真實漢字轉換可用。

**預期：** 每一種缺失／無法讀取／格式不相容都在接管前失敗，不出現空辭典、整頁方塊字或「更新成功但轉換消失」；失敗路徑沒有 launcher `EXIT` trap 的 sync／reboot 行為。

**證據：** 各案例的錯誤窗照片、前後 PID／Wi-Fi／uptime、使用者資料雜湊、preflight 日誌及修復後啟動結果。

### ENV-04 — 回滾到已知良好版本

**時機：相關變更。風險：`UI`／`WRITE`。**

1. 保留新版產生的測試資料與日誌，只回滾發佈說明所支援的程式與 launcher 檔案。
2. 啟動舊版，開啟測試稿並正常離開。

**預期：** 在宣告的相容範圍內可啟動且原稿不被改寫或降級。若資料／辭典格式不支援回滾，必須在 release notes 明寫，並將本項標為 `BLOCKED` 而非 `PASS`。

**證據：** 新舊版 commit、雜湊、相容性說明、日誌。

### ENV-05 — 隔離 WAL I/O probe

**時機：相關變更。風險：`WRITE`。**

1. 確認沒有 Momoji 執行，記錄正式資料雜湊，且下列有效案例的 `MOMOJI_HOME` 不是正式資料目錄。
2. 分別以未設定／空值／相對路徑／正式目錄／正式目錄子路徑執行 `--probe-wal`，確認每例都在任何 `[wal-probe]` 輸出前以 `[env]` 錯誤非零拒絕，且正式資料雜湊不變。
3. 在裝置維護 shell 執行有效隔離案例：

```sh
MOMOJI_HOME=/mnt/onboard/.adds/momoji-acceptance \
  /mnt/onboard/.adds/momoji/momoji --probe-wal \
  >/tmp/momoji-acceptance-wal-probe.log 2>&1
```

4. 保存輸出，檢查 `readback verify` 的 content／CRC32、`probe finished`、是否有 `FAILED`，以及隔離目錄下的 `.probe_tmp` 已清理。
5. 確認正式資料未新增或改變任何檔案；保存證據後才清理整個 `momoji-acceptance` 測試根目錄。

**預期：** 無效 home 全部在寫入前拒絕；有效案例所有 readback 均為 `OK`，結尾為 `[wal-probe] probe finished`，沒有 `FAILED`，`.probe_tmp` 不存在。`sync_data` 若依設計降級為 `sync_all`，應記錄但不單獨判失敗。

**注意：** 此入口的 probe 內部失敗（含 readback content／CRC32 驗證）現在會回傳非零 exit code，但 **exit code 0 仍不是唯一的通過依據**：驗收時不可只看 exit code，仍須檢查日誌（`readback verify` 為 `OK`、`probe finished`、無 `FAILED`）與 `.probe_tmp` 已清理。不得在正式 `MOMOJI_HOME` 執行，也不得把它寫成唯讀 WAL 檢查。

## 5. 保存與復舊

### SAVE-01 — 小稿立即保存與 USB 讀回

**時機：每次發版。風險：`UI`／`WRITE`。**

1. 開啟 `accept-small.txt`，追加 `ACCEPT-SAVE-01`，按 `Ctrl+S`。
2. 看到保存成功且沒有未保存錯誤後，正常回 Kobo 並安全退出 USB。
3. 對正式檔做完整內容或 SHA-256 比對。

**預期：** 內容恰好是初始稿加一次哨兵，無重複、截斷或結尾換行變化；其他 `accept-` 原稿不變。USB 檢視 `accept-small.txt` 修改時間應符合 Kobo 原生時區的本地牆上時間，啟動日誌應含 `[time]` 核心時區同步紀錄且 `epoch_delta=0s`（無時鐘跳變警告）。

**證據：** 預期與實際雜湊、保存／退出日誌。

### SAVE-02 — 背景自動存檔不是退出時才保存

**時機：相關變更。風險：`DESTRUCTIVE`。**

1. 準備只會終止測試 Momoji PID 的延遲異常終止機制，並預留超過小稿目前自動保存間隔的時間。
2. 編輯 `accept-small.txt`，不按 `Ctrl+S`、不切稿、不休眠；等待背景保存到期。
3. 在背景保存完成後、任何強制 flush 前異常終止測試實例。
4. 重啟後先檢查正式檔及殘留候選，再決定是否需要復舊操作。

**預期：** 正式檔已含最後哨兵，證明不是退出／休眠時的強制 flush；若出現復舊候選，其內容亦不得缺漏最後已確認保存的哨兵。無法區分背景保存與正常退出保存時，本項必須記為 `BLOCKED`。

**證據：** 編輯與終止時間、異常終止方式、終止前後檔案與日誌。

### SAVE-03 — 多原稿與同稿雙窗不串稿

**時機：相關變更。風險：`UI`／`WRITE`。**

1. 準備 `accept-a.txt` 與 `accept-b.txt`，分別追加不同哨兵。
2. 在一般切稿、分割雙稿與同稿雙視角各完成一次編輯及保存。
3. 結束分割並正常離開，逐一比對兩份正式檔。

**預期：** 每個哨兵只出現在預期原稿；焦點切換不產生額外編輯；結束分割不靜默丟棄任一窗的變更。

**證據：** 兩稿預期／實際內容、操作順序。

### SAVE-04 — 大稿 WAL append 與壓縮

**時機：相關變更。風險：`UI`／`WRITE`。**

1. 開啟 `accept-large.txt`，先建立已保存基準，再追加唯一哨兵並等待背景 WAL append。
2. 保存 `.wal` 路徑或 WAL append 日誌作為路徑證據。
3. 再編輯並執行立即保存，必要時重複至達到 compaction；正常離開後比對正式檔。

**預期：** WAL 階段不直接破壞正式基準；compaction 後正式檔包含所有已保存哨兵且順序正確，不再殘留已過時 WAL。

**證據：** 各階段檔案雜湊、WAL 狀態與保存日誌。

### REC-01 — 接受 `.tmp` 復舊

**時機：每次發版。風險：`DESTRUCTIVE`。**

1. 只放置「`.tmp` 衝突」fixture 並啟動。
2. 確認對話框顯示的是 `accept-tmp.txt`，按 `Y`。
3. 正常離開並比對三個相關路徑。

**預期：** 正文為 `復旧版です。` 與 `ACCEPT-RECOVERY`；`.tmp` 不再存在；正式檔為復原內容；原正式版保存在 `.bak`，且沒有重複追加。

**證據：** 對話框照片、復原前後三檔內容。

### REC-02 — 拒絕與保留 `.tmp` 候選

**時機：相關變更。風險：`DESTRUCTIVE`。**

1. 重建 `.tmp` 衝突 fixture，啟動後按 `N`；確認正式版內容及候選檔狀態。
2. 再重建 fixture，啟動後按 `Esc`，正常離開並再次啟動。

**預期：** `N` 刪除候選且保留正式版；`Esc` 不修改正式版或 `.tmp`，下次啟動仍再次詢問。保留期間的其他保存不得覆寫被保留的 `.tmp`。

**證據：** 兩輪 fixture 雜湊、對話框與日誌。

### REC-03 — 正式檔遺失時由 `.bak` 復原

**時機：相關變更。風險：`DESTRUCTIVE`。**

1. 只放置「備份復原」fixture 並啟動。
2. 按 `Y`，正常離開後比對正式檔。

**預期：** 新建的 `accept-bak.txt` 與原 `.bak` 內容一致；復原過程不以無效或遺失的正式檔覆寫唯一備份。

**證據：** 復原前後目錄清單與雜湊。

### REC-04 — 相同 `.tmp` 與刻意空白稿不誤報

**時機：相關變更。風險：`DESTRUCTIVE`。**

1. 分別放置「相同 `.tmp`」及「刻意空白稿」fixture，各執行一次乾淨啟動。
2. 檢查是否出現復舊對話框及檔案變化。

**預期：** 相同 `.tmp` 被靜默清理且不顯示衝突；空白正式檔視為有效使用者內容，不被舊 `.bak` 自動覆寫。

**證據：** 啟動畫面、前後目錄與內容雜湊。

### REC-05 — 無效 WAL 不覆蓋正式稿

**時機：相關變更。風險：`DESTRUCTIVE`。**

1. 放置「損毀 WAL」fixture 並啟動。
2. 開啟 `accept-corrupt.txt`，確認內容後正常離開。
3. 檢查原 WAL 與隔離檔。

**預期：** 正式稿仍逐 byte 等於 `ACCEPT-CORRUPT-MAIN` 所在版本；無效 WAL 被移至 `.wal/accept-corrupt.txt.wal.corrupt`，原路徑不再被當成有效 WAL；日誌有 quarantine 診斷。

**證據：** 正式稿、原 WAL、隔離 WAL 雜湊與日誌。

### REC-06 — 有效 WAL replay 與外部修改衝突

**時機：重大發版。風險：`DESTRUCTIVE`。**

1. 由 `SAVE-04` 產生「正式檔仍是基準、WAL 已含一個哨兵」的真實狀態，在 compaction 前異常終止測試實例。
2. 第一部分：不做外部修改直接重啟，確認 WAL replay 後正式稿包含基準與哨兵。
3. 第二部分：重新建立相同狀態，異常終止後透過 USB 對正式稿加入不同的外部哨兵，再啟動。

**預期：** 第一部分回放成功，內容只套用一次；第二部分保留外部修改後的正式稿，不以 WAL 覆寫，並留下 `.wal/accept-large.txt.wal.conflict` 與衝突日誌。

**證據：** 基準、WAL、外部修改版、最終正式稿與隔離檔雜湊。若沒有可重現的有效 WAL fixture 或受控異常終止，本項為 `BLOCKED`，不得以無效 WAL 測試代替。

## 6. 故障保護與電源

### FAIL-01 — 原稿保存失敗會中止休眠

**時機：每次發版。風險：`DESTRUCTIVE`。**

1. 備份後，在 Momoji 未執行時準備 `accept-fail.txt`，並建立**目錄** `D/accept-fail.txt.tmp.save`，使 staging file 無法建立。
2. 啟動並開啟 `accept-fail.txt`，追加唯一哨兵，按 `Ctrl+S`。
3. 確認未保存警告後按電源鍵。
4. 保存日誌與畫面證據；清理 blocker 前，不得把後續正常保存算作本項結果。

**預期：** 立即保存回報失敗，編輯內容與 dirty 狀態仍在；按電源鍵後不出現睡眠畫面、不進入 suspend，畫面提示「保存失敗のため休眠を中止しました」，日誌含 `aborting suspend to protect unsaved data`。

**證據：** 錯誤畫面、日誌、fixture 目錄狀態。測試後只在已保存證據且接受測試哨兵可丟棄時，依正常兩段退出流程離開並清理。

### FAIL-02 — 退出保存失敗需要再次明確確認

**時機：相關變更。風險：`DESTRUCTIVE`。**

1. 沿用 `FAIL-01` blocker，重新編輯測試稿。
2. 執行 `Koboに戻る` 的退出確認一次，觀察後再明確執行第二次確認。

**預期：** 第一次仍不退出，顯示「保存失敗！再度終了すると未保存のまま終了します」；第二次才允許未保存退出。若將內容復原至已保存版本，錯誤與第二次退出 latch 應解除，不得仍要求未保存退出。

**證據：** 各階段畫面、退出日誌與測試稿最終狀態。

### FAIL-03 — 輔助資料失敗不冒充原稿失敗

**時機：相關變更。風險：`DESTRUCTIVE`。**

1. 分別對 `momoji.conf` 與 `dict/learned_freq.tsv` 準備可還原的寫入失敗 fixture；一次只測一種。
2. 修改測試原稿並立即保存、切稿及正常退出。

**預期：** 原稿本身仍成功保存；提示明確區分設定或學習字典失敗，不顯示原稿未保存，也不阻擋正常操作。若原稿本身也失敗，仍適用 `FAIL-01`／`FAIL-02` 的保護。

**證據：** 原稿雜湊、輔助檔狀態、提示與日誌。

### PWR-01 — 有編輯時休眠與喚醒

**時機：每次發版。風險：`UI`／`WRITE`。**

1. 設定非預設亮度與色溫，在測試稿加入哨兵但不立即保存。
2. 按電源鍵，確認保存、睡眠畫面與前光關閉。
3. 等待至少一分鐘後喚醒，立即輸入另一個哨兵，再保存並離開。

**預期：** 休眠前先完成原稿 flush；喚醒後全畫面重繪、前光回到睡前狀態、鍵盤恢復且舊輸入不 replay；最終兩個哨兵各出現一次。

**證據：** `[sleep]`、`[wake]`、`suspend_frontlight`／`resume_frontlight` 日誌與原稿雜湊。

### PWR-02 — 重複休眠／喚醒循環

**時機：重大發版。風險：`UI`／`WRITE`。**

1. 在 `Momoji Debug` 下執行 50 次休眠／喚醒；每 10 次輸入唯一哨兵並檢查前光、畫面與鍵盤。
2. 比較開始、每 10 次與結束的 RSS、MemAvailable、process 狀態與錯誤日誌。
3. 保存並比對最終測試稿。

**預期：** 50 次均可操作，無越來越嚴重的卡頓、重複輸入、錯誤前光或持續性資源增長；五個循環哨兵各一次且其他內容不變。50 次是本文件的抽樣標準，不是硬體壽命保證。

**證據：** `crash_repro.log`、循環紀錄、最終原稿。

### PWR-03 — 長時間睡眠與充電狀態

**時機：重大發版。風險：`UI`／`WRITE`／`CONDITIONAL`。**

1. 在未充電狀態睡眠至少 8 小時後喚醒，確認保存、前光與重連。
2. 另在充電中重複一次較短睡眠／喚醒。

**預期：** 兩者均能依實際電池狀態正確恢復；充電中不得誤觸發低電量退出。若醒來時已符合低電量且未充電條件，應改按 `PWR-04` 判定，不可強求進入編輯畫面。

**證據：** 起訖時間、電池／充電狀態、日誌。

### PWR-04 — 低電量未充電的保存與關機

**時機：條件具備時；電源相關變更不得省略。風險：`UI`／`WRITE`／`CONDITIONAL`。**

1. 使用真實低電量且未充電的測試機，準備可辨識的未保存哨兵；不得改寫 sysfs 偽造電量。
2. 啟動或喚醒至低電量判斷發生，等待自動退出與關機。
3. 重新接電開機，比對測試稿與保存結果。

**預期：** 觸發條件符合 `LOW_BATTERY_EXIT_PCT` 與未充電規則；launcher 收到 RC 42 並關機而非重開機。若原稿保存成功，畫面與日誌表示已保存且內容一致；若保存失敗，現行協議仍以 RC 42 關機，但必須明確記錄失敗，不得記成保存成功。

**證據：** 電量、充電狀態、退出碼、關機結果、原稿雜湊。

## 7. 藍牙、輸入、顯示與 IME

### BT-01 — 冷開機配對與再次啟動重連

**時機：每次發版。風險：`UI`／`WRITE`。**

1. 從未配對狀態啟動，於 `[ 接続 ]` 掃描、配對並完成必要的 passkey／確認流程。
2. 輸入並保存哨兵，正常回 Kobo 後再次啟動。

**預期：** 配對對話框可完成且不重複卡住；就緒以實際 `uhid`／`evdev` 可輸入為準，不以 `ServicesResolved` 或空 UUID 誤判；第二次啟動不必重新配對即可輸入。

**證據：** 鍵盤型號、配對過程照片、藍牙與輸入日誌。

### BT-02 — 意外斷線與被動回連

**時機：相關變更。風險：`UI`／`WRITE`。**

1. 編輯中關閉鍵盤，等待狀態改變後再開啟。
2. 觀察有限主動重試及之後的待命行為，再從鍵盤發起回連。
3. 連續執行 20 次，每次輸入一個唯一字元或哨兵。

**預期：** 不崩潰、不卡死主執行緒、不建立重複 reader；恢復後每個輸入恰好一次。主動重試次數與待命行為符合現行 reconnect 狀態機，而非無限重試。

**證據：** 20 次結果表、藍牙／evdev 日誌、最終文字。

### BT-03 — 休眠重連與舊節點清理

**時機：每次發版。風險：`UI`／`WRITE`。**

1. 在已配對狀態休眠，喚醒後等待自動重連。
2. 若第一次未成功，觀察後續有限重試；恢復後連續輸入並檢查是否重複。
3. 重複 10 次，與 `PWR-02` 的循環可合併，但每項證據需可分別辨識。

**預期：** 睡前舊 UHID 被清理，醒後以真實輸入節點判定就緒；最多使用現行 wake retry 次數，失敗後可被動等待，不反覆送出舊事件。

**證據：** 每次睡眠／喚醒與輸入結果、相關日誌。

### BT-04 — 配列與藍牙裝置身分

**時機：相關變更／條件具備時。風險：`UI`／`CONDITIONAL`。**

1. 分別以 US ANSI、JIS、Mac JIS 鍵盤驗證模式切換、轉換、方向鍵與主要快捷鍵。
2. 若鍵盤使用 BLE RPA，重新配對並觀察位址變化後的顯示名稱與重連目標。
3. 在 D-Bus `Device1.Alias` 與 `Device1.Name` 皆為空、且 `/data/misc/bluedroid/bt_config.conf` 的 `[lowercase_mac]` 區段含有 `Name` 時，檢查 `[ 接続 ]` 列表與 `momoji.log`（含 `MOMOJI_BT_DEBUG=1`）。

**預期：** 鍵帽與輸入一致；Alias／Name 為空時仍以 `bt_config.conf` 對應 `[lowercase_mac]` 的 `Name` 補回（不誤用 `[Adapter]` 本機名稱，無紀錄時才退回 MAC），且日誌絕不輸出 `LinkKey`／`LE_LOCAL_KEY_*`；RPA 位址變化不造成永久連到錯誤目標。沒有對應鍵盤的子項記為 `N/A` 並列型號，不得宣稱整列通過。

**證據：** 鍵盤與配列矩陣、必要時的隱私遮罩日誌。

### BT-05 — Classic BT HID 首配單次連線、反序 `uniq` 驗身與重連目標保存

**時機：相關變更／條件具備時。風險：`UI`／`WRITE`／`CONDITIONAL`。**

1. 以 `MOBO K2TF83J`（Classic BT HID，`Class=0x2540`）或其他可重現反序 `uhid` `uniq` 的鍵盤，從未配對且沒有其他活動 `uhid` 鍵盤的狀態開始。
2. 只點擊一次連線並完成配對，不以第二次手動點擊補救；成功後輸入唯一哨兵，並對照 D-Bus 正序 `Address` 與 sysfs 反序 `uniq`。
3. 正常離開再啟動，確認重連目標保存的是 D-Bus 正序 MAC，且現有鍵盤可被 live adoption 採用並恢復輸入。

**預期：** 首次配對後的暫態 ACL 若未建立 HID，只在安全條件下重建 ACL 並重試一次；單次點擊即可輸入，不等待 `ServicesResolved`，也不因反序 `uniq` 誤判 HID 未建立或漏存重連目標。沒有符合條件的鍵盤時記為 `N/A` 並列明原因。

**證據：** 鍵盤型號、單次點擊操作紀錄、Pair／Connect／Disconnect 與 `uhid` sysfs 日誌、輸入哨兵及前後重連目標。

### DISP-01 — 四方向、觸控與工作區

**時機：每次發版。風險：`UI`。**

1. 用 `Ctrl+O` 依序切換四方向，每個方向點選固定的選單項目與正文位置。
2. 在每個方向檢查直排或橫排正文、選字列、大綱、分割與復舊／退出對話框。
3. 回到初始方向，按 `Ctrl+R` 全刷。

**預期：** 畫面方向與觸控命中一致，無旋轉偏移、裁切或錯窗焦點；全刷後無異常殘影。像素基準仍由 simulator golden 負責，本項驗證實機座標與顯示整合。

**證據：** 四方向照片、每個固定觸控點結果。

### DISP-02 — 前光邊界、raw 讀回與喚醒還原

**時機：相關變更。風險：`UI`／`WRITE`。**

1. 依序設定亮度／色溫：0% 後改色溫、最低非零亮度的全冷與全暖、50%／50%、100% 全冷、100%／50%、100% 全暖。
2. 每個組合執行一次休眠／喚醒，利用 `suspend_frontlight` 日誌保存睡前 `(led, leda, ledb)`，並記錄 `resume_frontlight` 的 target／actual。
3. 依硬體 SSOT 的公式離線核算每組通道與相對總電流，觀察改色溫與喚醒時是否有白閃。

**預期：** 0% 改色溫不點亮通道；每組 `leda`、`ledb` 與相對總電流均不超過 SSOT 上限；喚醒 target／actual 一致，readback mismatch 最多依設計重試一次且最終正確；無異常白閃。

**證據：** 每組 UI 設定、raw 三元組、計算結果、前光日誌與必要的照片／影片。

### IME-01 — 真實資產轉換與使用者辭典

**時機：每次發版。風險：`UI`／`WRITE`。**

1. 使用真實 Mozc 完成整句轉換、文節移動、伸縮、候選列與同音語短註。
2. 在隔離 `user_dict.tsv` 加入固定專有名詞，執行 `辞書再読込`，再次轉換。
3. 確定候選以觸發學習，保存並正常離開。

**預期：** 不是空系統辭典降級；選字與短註正確，使用者詞數更新且自訂詞可命中；原稿、自訂辭典與學習保存錯誤不互相混淆。

**證據：** 輸入序列、預期／實際文字、辭典詞數與日誌。

### IME-02 — Unicode 字簇編輯

**時機：相關變更。風險：`UI`／`WRITE`。**

1. 在 `accept-unicode.txt` 各類字簇前後移動游標並逐次 Backspace／Delete。
2. 對 ZWJ emoji 與結合濁點執行選取、剪下、貼上、Undo／Redo。
3. 保存並以 Host 的 Unicode 工具比對完整文字。

**預期：** 每次編輯以 grapheme cluster 為單位，不留下半個結合序列或損毀 UTF-8；Undo／Redo 還原相同內容。

**證據：** 操作序列、預期／實際 Unicode 字串與雜湊。

## 8. 長時間與異常診斷

### SOAK-01 — 長時間編輯與閒置

**時機：重大發版。風險：`UI`／`WRITE`。**

1. 以 `Momoji Debug` 執行至少 2 小時，包含連續輸入、長文捲動、30 分鐘閒置與多次保存。
2. 比較開始、每 30 分鐘及結束的 RSS、MemAvailable、uptime 與背光。
3. 正常離開，保存 `crash_repro.log` 並比對測試稿。

**預期：** 無 OOM、watchdog、crash、無法解釋的持續資源增長或保存錯誤；所有哨兵恰好一次。Debug 心跳本身造成的 I/O 與效能變化應列入觀察，不拿此輪作為無干擾 latency 基線。

**證據：** `crash_repro.log`、時間表、最終原稿。

### SOAK-02 — 異常終止後證據完整

**時機：相關變更。風險：`DESTRUCTIVE`。**

1. 在可還原的測試稿上，以受控方式異常終止 Debug 實例。
2. 在 launcher 重開機前後保存可用證據；重開機後檢查 `crash_repro.log`、一般日誌及 pstore／dmesg 摘要。
3. 再啟動一次，確認復舊流程可處理留下的測試狀態。

**預期：** 日誌含退出碼、記憶體、背光與核心摘要；復舊不靜默選錯版本。若 launcher 已重開機導致 `/tmp` 消失，必須仍有持久證據或明確標記缺口，不得寫成完整通過。

**證據：** 持久日誌、終止方式、復舊結果。

## 9. 建議執行順序與交付格式

### 9.1 固定順序

1. Host 真資產門禁與 ARMv7 build 通過，記錄 commit／雜湊。
2. `ENV-01`、`ENV-02`，再完成更新包案例。
3. 非破壞性的 `SAVE`、`BT`、`DISP`、`IME` 與正常 `PWR`。
4. 長時間測試與低電量等條件案例。
5. 備份確認後，執行 `REC`、`FAIL` 與異常終止案例。
6. 清除所有 `accept-` fixture 與隔離 `MOMOJI_HOME`，還原測試前資料。
7. 最後再啟動一次正常版本，確認裝置可寫作、保存並回到 Kobo。

### 9.2 單輪結果表

將下表複製到 release issue 或驗收報告，不把每輪歷史結果追加到本文件：

| ID | 結果 | 實際觀察／內容雜湊 | 證據位置 | Issue／備註 |
| --- | --- | --- | --- | --- |
| ENV-01 |  |  |  |  |
| ENV-02 |  |  |  |  |
| ENV-03 |  |  |  |  |
| SAVE-01 |  |  |  |  |
| REC-01 |  |  |  |  |
| FAIL-01 |  |  |  |  |
| PWR-01 |  |  |  |  |
| BT-01 |  |  |  |  |
| BT-03 |  |  |  |  |
| DISP-01 |  |  |  |  |
| IME-01 |  |  |  |  |
| 其他本次適用案例 |  |  |  |  |

發佈結論只能選：

- **GO**：所有本次適用的阻擋案例均 `PASS`，證據齊全。
- **NO-GO**：任一阻擋案例 `FAIL`，或資料安全／硬體安全證據不完整。
- **HOLD**：仍有適用的 `BLOCKED`，或低電量等必要條件尚未完成；不得以「CI 已綠」直接改為 GO。
