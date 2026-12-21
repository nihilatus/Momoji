# 2026-12-21 Root Shell `mtkbtd-launcher.sh` 程序樹與 D-Bus Activation 查核

> 情境：原生系統（Nickel）開啟中，維護者經 SSH 於 root shell 唯讀查核，目的為處理社群回報的 `btservice` 自旋／被 kill 現象之前，先釐清 `/usr/local/Kobo/mtkbtd-launcher.sh` 的啟動模型、程序父子鏈與 D-Bus activation 入口；PID（1500／1501／1503）與同日稍早的 [power-toggle 紀錄](2026-12-21_root-shell_btservice-daemon-lifecycle-across-power-toggle.md)相同。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（本資料夾其餘紀錄的預設機型／韌體）。
> 範圍：`mtkbtd-launcher.sh` 全文、`/proc/1500`／`1501`／`1503` 的 `PPid`、`/usr/share/dbus-1/system-services/` 列表與 `com.kobo.mtk.bluedroid.service` 全文、`GetConnectionUnixProcessID` 對 `com.kobo.mtk.bluedroid` 的回傳 PID。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：兩批 transcript 依維護者貼上原文照錄；第二批開頭一行未完成的重貼指令殘段已移除（其後完整指令與輸出照錄）；service 檔末行 `User=root` 後無換行、與 shell prompt 相連，照原文保留；終端寬度折行照原文保留，未接回。無 MAC、鍵盤名稱或金鑰材料，無需遮罩。
> 限制：本次為現況快照，未捕捉自旋／被 kill 事件本身（逐 thread 的 tick 與 state、`dmesg` 的 killer 訊息、重生時間均未採）；script 無迴圈只能排除 script 層重生，`mtkbtd` 內部是否會重生 `btservice` 未驗證。

## 結果摘要

- `mtkbtd-launcher.sh` 全文只有兩行：設定 `LD_LIBRARY_PATH` 後於前景執行 `/usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug`。無迴圈、無 watchdog、無 sleep／重生邏輯；`mtkbtd` 結束時 `sh` 隨之結束。
- 程序樹不是並列關係：PID 1 → `sh`（1500）→ `mtkbtd`（1501）→ `btservice`（1503）。`btservice` 是 `mtkbtd` 的 child；`mtkbtd` crash 時 `btservice` 依 Unix 慣例被 PID 1 收養而殘留，與 SSOT §2 的 stale daemon quirk 機制一致（孤兒殘留本身未於本次直接觀測 crash 事件）。
- D-Bus activation 與開機啟動收斂到同一個入口：`com.kobo.mtk.bluedroid.service` 的 `Exec=/usr/local/Kobo/mtkbtd-launcher.sh`、`User=root`，沒有第二條分歧的啟動路徑。
- bus name `com.kobo.mtk.bluedroid` 由 `mtkbtd`（1501）持有，不是 `btservice`（1503）：`GetConnectionUnixProcessID` 回傳 `1501`。
- 對現行 `stop_mtk_processes`（僅殺 `mtkbtd`＋`btservice`）的含義：script 層不會在殺掉 `mtkbtd` 後重生搶奪，設計假設成立，本次封存不改程式碼；`mtkbtd` 內部是否重生 `btservice` 仍待自旋／kill 事件當下採樣區分。

## 原始 transcript（第一批：launcher 原文、PPid、service 列表）

```text
[root@kobo ~]# cat /usr/local/Kobo/mtkbtd-launcher.sh
#!/bin/sh
LD_LIBRARY_PATH=/usr/local/Kobo /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
[root@kobo ~]# grep PPid /proc/1500/status /proc/1501/status /proc/1503/status
/proc/1500/status:PPid: 1
/proc/1501/status:PPid: 1500
/proc/1503/status:PPid: 1501
[root@kobo ~]# ls /usr/share/dbus-1/system-services/
com.kobo.mtk.bluedroid.service   org.bluealsa.service
name.marples.roy.dhcpcd.service  org.bluez.service
[root@kobo ~]#
```

## 原始 transcript（第二批：service 檔全文、bus name 持有者）

```text
[root@kobo ~]# cat /usr/share/dbus-1/system-services/com.kobo.mtk.bluedroid.service
[D-BUS Service]
Name=com.kobo.mtk.bluedroid
Exec=/usr/local/Kobo/mtkbtd-launcher.sh
User=root[root@kobo ~]# dbus-send --system --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus.G
etConnectionUnixProcessID string:com.kobo.mtk.bluedroid
method return sender=org.freedesktop.DBus -> dest=:1.20 reply_serial=2
   uint32 1501
[root@kobo ~]#
```
