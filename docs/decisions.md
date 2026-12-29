# Momoji 產品與架構決策紀錄

> **狀態：維護者已確認（2026-12-29）**
>
> **目的：** 集中記錄 Momoji 的明確不做事項（Non-Goals）、已確立的架構與產品收斂方向，以及目前尚未收斂的項目，避免後續開發或 AI 協作反覆重開已定案議題。
>
> **權威性說明：** 硬體／OS 事實的單一真相來源仍為 [docs/hardware/kobo-clara-bw.md](hardware/kobo-clara-bw.md)；開發守則見 [AGENTS.md](../AGENTS.md)；模組索引見 [docs/developer-map.md](developer-map.md)。本文件只記錄「做與不做的收斂決策」，不重抄硬體規格。

---

## 一、明確不做（Non-Goals）

| 項目 | 結論 | 原因與證據 |
| :--- | :--- | :--- |
| **USB OTG / 有線 USB HID 鍵盤** | 不做（硬體不可行） | `/proc/device-tree/extcon_iddig` 無 `id-gpio`/`vbus-gpio`，無 Type-C role controller，`extcon0` 永久為 `USB_HOST=0`；無法在原廠核心／DTB 切換為主機模式（[硬體 SSOT §5](hardware/kobo-clara-bw.md#5-usb-otg--wired-keyboard--explicitly-unsupported-non-goal)）。 |
| **藍牙鍵盤喚醒深度休眠（Bluetooth Wake）** | 不做 | 核心沒有任何 MTK WMT／藍牙喚醒源（`consys 3v3_en`/`1v8_en` 僅為電源輸出腳）；可從 `mem` 休眠喚醒的來源包含電源鍵、Hall 皮套、USB/AC、RTC、低電量，以及受 `gSleep_Mode_Suspend` 控制的觸控（`cyttsp5_i2c_adapter`），不含藍牙（[硬體 SSOT §4](hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend)、[wakeup sources & GPIO](hardware/logs/2026-12-22_root-shell_wakeup-sources-and-gpio.md)）。Hall 皮套是否納入軟體休眠／喚醒觸發，見下一列。 |
| **磁吸皮套（Hall sensor `gpio-426` / `event0`）休眠／喚醒整合** | 不做（不整合皮套開合觸發） | 硬體層面上，Hall 是可從 `mem` 休眠喚醒的來源之一，且 `event0` 會回報訊號（非標準 `SW_LID`），與上一列藍牙無喚醒源的情況不同；軟體層面上則不把皮套開合接進休眠／喚醒流程——Momoji 自行發起的休眠／喚醒僅由電源鍵控制，皮套開合不會自動觸發切換（[硬體 SSOT §3](hardware/kobo-clara-bw.md#3-input--evdev--virtual-input-nodes)、[硬體 SSOT §4](hardware/kobo-clara-bw.md#4-display-frontlight-power--suspend)、[wakeup sources & GPIO](hardware/logs/2026-12-22_root-shell_wakeup-sources-and-gpio.md)）。 |
| **Wi-Fi AP 模式／無線傳檔／雲端同步** | 不做（產品定位） | 原廠 userspace 缺少所需元件（無 `mac80211`、`hostapd`、`udhcpd`、`iptables`，且 `wpa_supplicant` 未含 `CONFIG_AP`）；但驅動宣告 AP 能力（實機未驗證），技術上可自備元件實作。本專案不做是基於產品定位「免手機、免 Wi-Fi、零分心」單機終端，且不引入額外常駐服務；傳檔維持原廠 USB Mass Storage（[硬體 SSOT §1](hardware/kobo-clara-bw.md#1-platform-os--filesystem)）。 |
| **USB 有線網路（RNDIS／CDC-ECM／NCM）正式使用者功能** | 不做（僅保留開發／除錯用 RNDIS 腳本） | 核心僅內建 RNDIS 與 Mass Storage，無 ECM/NCM 或可載入模組，且共用唯一 UDC `11211000.usb`；`tools/rndis/usb_rndis.sh` 僅供開發／除錯使用，不納入 release bundle（[硬體 SSOT §5](hardware/kobo-clara-bw.md#5-usb-otg--wired-keyboard--explicitly-unsupported-non-goal)、[除錯指南](rndis-ssh-debugging.md)）。 |
| **暫停並原地復活 Nickel（`SIGSTOP` 熱切回書庫）** | 不做 | 進入時直接終止 `nickel` 與 userspace 看門狗（`sickel`/`fickel`/`hindenburg`）；退出一律由 launcher 執行重開機或低電量關機（`rc=42`）（[AGENTS.md](../AGENTS.md)）。 |
| **多機型抽象／標準 BlueZ 後端／非 Linux 平台相容層** | 主幹不做 | 目前唯一實測機型為 Kobo Clara BW N365（MT8110 單核、`hwtcon`、`com.kobo.mtk.bluedroid`）；主幹不維護未實測機型、標準 BlueZ 後端或跨平台 shim（僅維持既有模組隔離接縫，見 §二.5）。 |
| **缺資產降級啟動（空辭典／缺字型 fallback）** | 不做 | 三份字型與兩份 Mozc 二進位辭典都是必要資產；`--check-assets` preflight 未通過時必須留在 Nickel，避免空辭典或整頁方塊字（[developer-map.md](developer-map.md)）。 |
| **移植 Google Mozc C++ 引擎本體或魔改全局 POS 權重** | 不做 | 違反純 Rust 靜態連結邊界，且 Mozc OSS 不含商用版私有搭配模型，無法根治同品詞同音異義冷啟動問題；已知侷限交由學習表／`user_dict.tsv` 處理（[Mozc OSS 侷限與不修正邊界](ime-mozc-oss-limitations.md)）。 |
| **為追求微秒級低延遲而犧牲功能正確性、穩定性或待機省電的優化** | 不做 | 單核 MT8110 搭配 E-Ink 刷新主導延遲；功能正確性（含轉換正確性）是不可交換的前提，優化優先序固定為：**防死當重開／防掉稿 ＞ 可除錯性 ＞ 待機省電 ＞ 體感微調**。 |
| **`btservice` 背景 CPU 自旋監控與定時重啟** | 不做（維持主動開／關藍牙失敗時的被動重啟復原） | 原先懷疑與「不明硬重啟」有關的 `btservice` 背景自旋屬未證實社群傳聞；RNDIS SSH 即時監控已確認先前的硬重啟元兇為 `sickel` 透過 session D-Bus 復活（[sickel 實測日誌](hardware/logs/2026-12-22_root-shell_sickel-dbus-activation-and-reboot.md)），當時 `btservice` 並未自旋（`tk=80`），平時亦處於閒置（[硬體 SSOT §2](hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus)）。現有程式保留開／關藍牙失敗或 `Powered=false` 時的一次性 `mtkbtd`/`btservice` 重啟復原（`mtk/adapter/power.rs`），不額外做背景 CPU 輪詢。 |
| **DTP 級日文組版（兩端對齊／動態約物縮排矩陣／打破零重排ルビ／隱式ルビ）** | 不做（保留固定格網、零重排顯式ルビ與局部刷新穩定性） | 定位為單核 E-Ink 純文字寫作終端而非出版 DTP 軟體；逐項盤點與暫緩觀察項見 [日本語組版與印刷慣例邊界](japanese-typography-conventions.md)。 |

---

## 二、已確立的核心方向與技術邊界

1. **純 Rust 靜態連結與極簡 runtime 依賴**：runtime 僅允許 `libc`、`swash`、`unicode-segmentation`、`zbus`（無 `tokio`、`serde`、`clap`、`anyhow`、C 函式庫），並由 `repo_hygiene` 與 `arch_deps` 自動把關（[AGENTS.md](../AGENTS.md)）。
2. **資料安全與 FAT32 防禦優先**：原稿、設定、學習辭典集中於 `/mnt/onboard/.adds/momoji/`，走原子寫入＋`.bak`＋WAL；休眠前沖刷原稿失敗必須中止休眠並留在前景警告；暫存與活 log 僅放 `/tmp`，禁寫 `/var/log`、`/var/lib`（兩者皆為 16 KB `tmpfs`）。
3. **單核友善與非阻塞主迴圈**：慢速 I/O（D-Bus、`evdev`、背景存檔）隔離在背景執行緒；主迴圈合併批次輸入為單次刷新，長文件排版採預算制增量收斂。
4. **實機證據優先於桌面假設**：硬體與 OS 行為以 [docs/hardware/kobo-clara-bw.md](hardware/kobo-clara-bw.md) 與 [docs/hardware/logs/](hardware/logs/README.md) 歸檔證據為準；驗證閘門採 `cargo xtask verify --host` 搭配實機驗收矩陣 [kobo-clara-bw-acceptance-matrix.md](hardware/kobo-clara-bw-acceptance-matrix.md)。
5. **輕量接縫（fork 友善，非通用框架）**：保留機型與語言的既有替換邊界——不將 N365 硬體細節滲入核心，並將介面文案、輸入法邏輯與語系排版／專屬功能開關收斂於既有接縫（見 [developer-map.md](developer-map.md) §4.1），方便 fork 維護外側實作並持續合併上游核心改善。相對地，主幹仍以 N365 與日文創作體驗為唯一目標，不為未實測目標預建通用抽象層、執行期多語切換或相容包袱，接縫簽名隨主幹需求演進、不承諾凍結。

---

## 三、尚未收斂／待實機觀察後決定（Open Items）

目前無。
