# 2026-12-21 Root Shell 藍牙 Daemon 生命週期與 CPU Tick 對照（原生系統 Power Toggle）

> 情境：原生系統（Nickel）開啟中，維護者經 SSH 於 root shell 唯讀擷取；同一 boot 內依序操作藍牙關閉靜置（A1）→ 打開藍牙（A2）→ 配對頁面掃描且鍵盤未開機（A3）→ Classic BR/EDR 鍵盤配對連線（A4，前兩次嘗試失敗、第三次成功）→ 關閉藍牙（A5）→ 關閉靜置逾一分鐘（A6）。每階段同步讀取 `ps`、`Adapter1.Powered`／`Discovering`（`Properties.Get`）、`mtkbtd`／`btservice` 的 `Threads`、`/proc/<pid>/stat` 的 `utime+stime`（欄位 14+15）tick 並以 3 秒窗複測，以及 `/dev/input/` 與 `/dev/hidraw*` 節點。另一個 SSH 視窗以 1 秒間隔輪詢 `/dev/input/event*` 與 `/dev/hidraw*` 數量，記錄配對期間節點出現時刻（P 段）。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（本資料夾其餘紀錄的預設機型／韌體；S0 時 `uptime` 為 3:12，`/dev/stpbt` 已存在）。
> 範圍：同一 boot 內藍牙 on／off 切換是否結束或新增 `wmt_launcher`／`mtkbtd-launcher.sh`／`mtkbtd`／`btservice` 程序、其 thread 數與 CPU tick 在各穩態與轉換窗的變化，以及 Classic HID 的 `event3`／`hidraw0` 節點出現時刻。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：兩段 transcript 依維護者貼上原文照錄；主段移除兩處 paste-ahead 混入的殘段（S0 的 `date` 輸出前混入的後續指令片段、A3 的 `ps` 輸出前混入的 `w* 2>&1`），並移除結尾的 SSH 連線位址與本機提示字樣（輸出照錄）；終端寬度折行照原文保留，未接回。未讀取 `GetManagedObjects` 或 `bt_config.conf`，無 MAC、鍵盤名稱或金鑰材料，無需遮罩。P 段輪詢時間戳有數個秒數缺漏（16:21:29、16:22:02、16:22:37），照原文保留。
> 限制：原生系統重新開機後 Wi-Fi 與藍牙都會自動開啟、無法保持全關，故本紀錄未採「冷開機且藍牙從未啟用」基線，只能證明同一 boot 內藍牙 Off 不結束既存 daemons。裝置未提供 `getconf`，已封存的 kernel config 也未列 `CONFIG_HZ`，tick 原值照錄、不換算成 CPU 秒，所有判讀以 3 秒窗 delta 表述。本次連線走 Classic BR/EDR；鍵盤可能雙模，其 BLE 模式未驗證，不得推論裝置僅支援 Classic。前一輪主觀觀察的鍵盤燈號延遲（約五秒）本次未同步計時，本檔僅錨定節點出現時刻 16:22:42。`load average` 全程約 5.0 且與藍牙開關無關，`btservice` 在各穩態窗為 S 狀態且 tick 平坦，其來源未在本輪追查。

## 結果摘要

- 程序生命週期：`wmt_launcher`（998）、`mtkbtd-launcher`（1500）、`mtkbtd`（1501）、`btservice`（1503）PID 在 A1–A6 全程不變，六個階段的 `ps` 輸出一致；配對成功後沒有新增任何相關 PID。
- Adapter 狀態讀回：A1／A5／A6 為 `Powered=false`、`Discovering=false`；A2 一打開藍牙即為 `Powered=true`、`Discovering=true`（Nickel 開藍牙即自動掃描，本紀錄沒有「Powered=true 但未掃描」的穩態）；A3、A4 維持 `true`／`true`，A4 連線後 `Discovering` 仍為 `true`。
- Thread 數：`mtkbtd` 全程 3；`btservice` 隨 adapter 狀態伸縮，關閉 11 → 開啟掃描 18 → 連線 19 → 關閉回 11。
- 節點：A1–A3 只有 `event0`–`event2` 且無 `hidraw*`；A4 出現 `event3` 與 `/dev/hidraw0`；A5 關閉藍牙後兩者消失。P 段 1 秒輪詢顯示兩節點在 16:22:42 的同一次取樣同時出現，且 16:21:24 起至 16:22:41 的前兩次失敗嘗試期間從未暫時出現。

| 階段 | 時刻 | Powered／Discovering | mtkbtd Threads | btservice Threads | mtkbtd tick（3 秒窗） | btservice tick（3 秒窗） | input 節點 |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| A1 關閉靜置 | 16:19:22 | false／false | 3 | 11 | 141→141 | 205→205 | event0–event2 |
| A2 開啟藍牙 | 16:20:07 | true／true | 3 | 18 | 147→147 | 234→234 | event0–event2 |
| A3 掃描、鍵盤未開 | 16:20:57 | true／true | 3 | 18 | 183→183 | 254→254 | event0–event2 |
| A4 Classic 連線 | 16:23:18 | true／true | 3 | 19 | 209→210 | 303→304 | +event3、hidraw0 |
| A5 關閉藍牙 | 16:24:00 | false／false | 3 | 11 | 213→213 | 312→312 | event0–event2 |
| A6 關閉靜置逾一分鐘 | 16:25:31 | false／false | 3 | 11 | 215→215 | 312→312 | event0–event2 |

- 窗間 tick 增量（轉換大多落在窗間）：A1→A2 `mtkbtd` +6、`btservice` +29；A2→A3 +36／+20；A3→A4 +26／+49（此窗含前兩次配對失敗，不能拆到單次嘗試）；A4→A5 +3／+8；A5→A6 +2／0。各穩態 3 秒窗內 `btservice` 為 0 tick，僅 A4 連線閒置窗 +1。
- Z 段欄位驗證：兩程序 `comm` 均無空白，`$14`／`$15` 確為 `utime`／`stime`，且皆為 `state=S`。

## 原始 transcript（主段）

```text
[root@kobo ~]# echo '=== S0 setup ==='; date '+%Y-%m-%d %H:%M:%S'; uptime; getconf CLK_TCK
=== S0 setup ===
2026-12-21 16:11:29
 16:11:30 up  3:12,  1 users,  load average: 5.00, 5.00, 4.22
/bin/sh: getconf: not found
[root@kobo ~]# ls -l /dev/stpbt /dev/uhid 2>&1
crw-rw----    1 root     root      192,   0 Dec 21 12:59 /dev/stpbt
crw-rw----    1 root     root       10, 239 May 15  2025 /dev/uhid
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice|wmt_launcher' | grep -v grep
  998 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
 1500 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1501 root      0:01 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1503 root      0:01 /usr/bin/btservice
[root@kobo ~]# for n in mtkbtd btservice; do for d in /proc/[0-9]*; do [ "$(cat $d/comm 2>/dev/null)" = "$n" ] && echo "
$n pid=${d#/proc/}"; done; done
mtkbtd pid=1501
btservice pid=1503
[root@kobo ~]# BT=1501; BTS=1503
[root@kobo ~]# sample() { for p in $BT $BTS; do printf '%s pid=%s ticks=' "$(date +%H:%M:%S)" "$p"; awk '{print $14+$15}
' /proc/$p/stat 2>/dev/null || echo MISSING; done; }
[root@kobo ~]# power() { for pr in Powered Discovering; do echo "-- $pr"; dbus-send --system --print-reply --reply-timeo
ut=3000 --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.freedesktop.DBus.Properties.Get string:org.bluez.Adapter1 stri
ng:$pr 2>&1 | grep -E 'boolean|Error|error'; done; }
[root@kobo ~]# threads() { grep Threads /proc/$BT/status /proc/$BTS/status; }
[root@kobo ~]#
[root@kobo ~]#
[root@kobo ~]#
[root@kobo ~]#
[root@kobo ~]#
[root@kobo ~]# echo '=== A1 BT OFF idle ==='; date '+%Y-%m-%d %H:%M:%S'; uptime
=== A1 BT OFF idle ===
2026-12-21 16:19:22
 16:19:22 up  3:20,  2 users,  load average: 5.00, 5.00, 4.55
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice|wmt_launcher' | grep -v grep
  998 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
 1500 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1501 root      0:01 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1503 root      0:02 /usr/bin/btservice
[root@kobo ~]# power; threads; sample; sleep 3; sample
-- Powered
   variant       boolean false
-- Discovering
   variant       boolean false
/proc/1501/status:Threads:      3
/proc/1503/status:Threads:      11
16:19:22 pid=1501 ticks=141
16:19:22 pid=1503 ticks=205

16:19:25 pid=1501 ticks=141
16:19:25 pid=1503 ticks=205
[root@kobo ~]# ls /dev/input/; ls /dev/hidraw* 2>&1
by-path  event0   event1   event2
ls: /dev/hidraw*: No such file or directory
[root@kobo ~]#

### UI 打開藍芽


[root@kobo ~]# echo '=== A2 BT ON idle ==='; date '+%Y-%m-%d %H:%M:%S'; uptime
=== A2 BT ON idle ===
2026-12-21 16:20:07
 16:20:07 up  3:21,  2 users,  load average: 5.00, 5.00, 4.58
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice|wmt_launcher' | grep -v grep
  998 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
 1500 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1501 root      0:01 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1503 root      0:02 /usr/bin/btservice
[root@kobo ~]# power; threads; sample; sleep 3; sample
-- Powered
   variant       boolean true
-- Discovering
   variant       boolean true
/proc/1501/status:Threads:      3
/proc/1503/status:Threads:      18
16:20:07 pid=1501 ticks=147
16:20:07 pid=1503 ticks=234
16:20:10 pid=1501 ticks=147
16:20:10 pid=1503 ticks=234
[root@kobo ~]# ls /dev/input/; ls /dev/hidraw* 2>&1
by-path  event0   event1   event2
ls: /dev/hidraw*: No such file or directory


### UI 打開藍芽的掃瞄，鍵盤還沒開啟

[root@kobo ~]# echo '=== A3 scanning, keyboard absent ==='; date '+%Y-%m-%d %H:%M:%S'; uptime
=== A3 scanning, keyboard absent ===
2026-12-21 16:20:57
 16:20:57 up  3:21,  2 users,  load average: 5.32, 5.07, 4.63
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice|wmt_launcher' | grep -v grep
  998 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
 1500 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1501 root      0:01 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1503 root      0:02 /usr/bin/btservice
[root@kobo ~]# power; threads; sample; sleep 3; sample
-- Powered
   variant       boolean true
-- Discovering
   variant       boolean true
/proc/1501/status:Threads:      3
/proc/1503/status:Threads:      18
16:20:57 pid=1501 ticks=183
16:20:57 pid=1503 ticks=254
16:21:00 pid=1501 ticks=183
16:21:00 pid=1503 ticks=254
[root@kobo ~]# ls /dev/input/; ls /dev/hidraw* 2>&1
by-path  event0   event1   event2
ls: /dev/hidraw*: No such file or directory

### 鍵盤配對成功
### 插曲 這次前兩次都沒配對成功 第三次才成功

[root@kobo ~]# echo '=== A4 Classic connected ==='; date '+%Y-%m-%d %H:%M:%S'; uptime
=== A4 Classic connected ===
2026-12-21 16:23:18
 16:23:18 up  3:24,  2 users,  load average: 5.20, 5.11, 4.71
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice|wmt_launcher' | grep -v grep
  998 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
 1500 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1501 root      0:02 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1503 root      0:03 /usr/bin/btservice
[root@kobo ~]# power; threads; sample; sleep 3; sample
-- Powered
   variant       boolean true
-- Discovering
   variant       boolean true
/proc/1501/status:Threads:      3
/proc/1503/status:Threads:      19
16:23:18 pid=1501 ticks=209
16:23:18 pid=1503 ticks=303
16:23:21 pid=1501 ticks=210
16:23:21 pid=1503 ticks=304
[root@kobo ~]# ls /dev/input/; ls /dev/hidraw* 2>&1
by-path  event0   event1   event2   event3
/dev/hidraw0

### UI 關閉藍芽

[root@kobo ~]# echo '=== A5 BT OFF again ==='; date '+%Y-%m-%d %H:%M:%S'; uptime
=== A5 BT OFF again ===
2026-12-21 16:24:00
 16:24:00 up  3:24,  2 users,  load average: 5.10, 5.09, 4.72
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice|wmt_launcher' | grep -v grep
  998 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
 1500 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1501 root      0:02 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1503 root      0:03 /usr/bin/btservice
[root@kobo ~]# power; threads; sample; sleep 3; sample
-- Powered
   variant       boolean false
-- Discovering
   variant       boolean false
/proc/1501/status:Threads:      3
/proc/1503/status:Threads:      11
16:24:00 pid=1501 ticks=213
16:24:00 pid=1503 ticks=312
16:24:03 pid=1501 ticks=213
16:24:03 pid=1503 ticks=312
[root@kobo ~]# ls /dev/input/; ls /dev/hidraw* 2>&1
by-path  event0   event1   event2
ls: /dev/hidraw*: No such file or directory
[root@kobo ~]#

### 靜置超過一分鐘

[root@kobo ~]# echo '=== A6 BT OFF idle 60s ==='; date '+%Y-%m-%d %H:%M:%S'; uptime
=== A6 BT OFF idle 60s ===
2026-12-21 16:25:31
 16:25:31 up  3:26,  2 users,  load average: 5.01, 5.06, 4.75
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice|wmt_launcher' | grep -v grep
  998 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
 1500 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1501 root      0:02 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1503 root      0:03 /usr/bin/btservice
[root@kobo ~]# power; threads; sample; sleep 3; sample
-- Powered
   variant       boolean false
-- Discovering
   variant       boolean false
/proc/1501/status:Threads:      3
/proc/1503/status:Threads:      11
16:25:31 pid=1501 ticks=215
16:25:31 pid=1503 ticks=312
16:25:34 pid=1501 ticks=215
16:25:34 pid=1503 ticks=312
[root@kobo ~]# ls /dev/input/; ls /dev/hidraw* 2>&1
by-path  event0   event1   event2
ls: /dev/hidraw*: No such file or directory
[root@kobo ~]# echo '=== Z stat fields ==='; for p in $BT $BTS; do awk -v p=$p '{print "pid="p" comm="$2" state="$3" uti
me="$14" stime="$15}' /proc/$p/stat; done
=== Z stat fields ===
pid=1501 comm=(mtkbtd) state=S utime=172 stime=44
pid=1503 comm=(btservice) state=S utime=129 stime=183
```

## 原始 transcript（P 輪詢段）

```text
[root@kobo ~]# echo '=== P poll input nodes ==='
=== P poll input nodes ===
[root@kobo ~]# while true; do printf '%s events=%s hidraw=%s\n' "$(date +%H:%M:%S)" "$(ls /dev/input/event* 2>/dev/null
| wc -l)" "$(ls /dev/hidraw* 2>/dev/null | wc -l)"; sleep 1; done
16:21:24 events=3 hidraw=0
16:21:25 events=3 hidraw=0
16:21:26 events=3 hidraw=0
16:21:27 events=3 hidraw=0
16:21:28 events=3 hidraw=0
16:21:30 events=3 hidraw=0
16:21:31 events=3 hidraw=0
16:21:32 events=3 hidraw=0
16:21:33 events=3 hidraw=0
16:21:34 events=3 hidraw=0
16:21:35 events=3 hidraw=0
16:21:36 events=3 hidraw=0
16:21:37 events=3 hidraw=0
16:21:38 events=3 hidraw=0
16:21:39 events=3 hidraw=0
16:21:40 events=3 hidraw=0
16:21:41 events=3 hidraw=0
16:21:42 events=3 hidraw=0
16:21:43 events=3 hidraw=0
16:21:44 events=3 hidraw=0
16:21:45 events=3 hidraw=0
16:21:46 events=3 hidraw=0
16:21:47 events=3 hidraw=0
16:21:48 events=3 hidraw=0
16:21:49 events=3 hidraw=0
16:21:50 events=3 hidraw=0
16:21:51 events=3 hidraw=0
16:21:52 events=3 hidraw=0
16:21:53 events=3 hidraw=0
16:21:54 events=3 hidraw=0
16:21:55 events=3 hidraw=0
16:21:56 events=3 hidraw=0
16:21:57 events=3 hidraw=0
16:21:58 events=3 hidraw=0
16:21:59 events=3 hidraw=0
16:22:00 events=3 hidraw=0
16:22:01 events=3 hidraw=0
16:22:03 events=3 hidraw=0
16:22:04 events=3 hidraw=0
16:22:05 events=3 hidraw=0
16:22:06 events=3 hidraw=0
16:22:07 events=3 hidraw=0
16:22:08 events=3 hidraw=0
16:22:09 events=3 hidraw=0
16:22:10 events=3 hidraw=0
16:22:11 events=3 hidraw=0
16:22:12 events=3 hidraw=0
16:22:13 events=3 hidraw=0
16:22:14 events=3 hidraw=0
16:22:15 events=3 hidraw=0
16:22:16 events=3 hidraw=0
16:22:17 events=3 hidraw=0
16:22:18 events=3 hidraw=0
16:22:19 events=3 hidraw=0
16:22:20 events=3 hidraw=0
16:22:21 events=3 hidraw=0
16:22:22 events=3 hidraw=0
16:22:23 events=3 hidraw=0
16:22:24 events=3 hidraw=0
16:22:25 events=3 hidraw=0
16:22:26 events=3 hidraw=0
16:22:27 events=3 hidraw=0
16:22:28 events=3 hidraw=0
16:22:29 events=3 hidraw=0
16:22:30 events=3 hidraw=0
16:22:31 events=3 hidraw=0
16:22:32 events=3 hidraw=0
16:22:33 events=3 hidraw=0
16:22:34 events=3 hidraw=0
16:22:35 events=3 hidraw=0
16:22:36 events=3 hidraw=0
16:22:38 events=3 hidraw=0
16:22:39 events=3 hidraw=0
16:22:40 events=3 hidraw=0
16:22:41 events=3 hidraw=0
16:22:42 events=4 hidraw=1
16:22:43 events=4 hidraw=1
16:22:44 events=4 hidraw=1
16:22:45 events=4 hidraw=1
16:22:46 events=4 hidraw=1
16:22:47 events=4 hidraw=1
16:22:48 events=4 hidraw=1
16:22:49 events=4 hidraw=1
16:22:50 events=4 hidraw=1
16:22:51 events=4 hidraw=1
16:22:52 events=4 hidraw=1
16:22:53 events=4 hidraw=1
16:22:54 events=4 hidraw=1
16:22:55 events=4 hidraw=1
16:22:56 events=4 hidraw=1
16:22:57 events=4 hidraw=1
16:22:58 events=4 hidraw=1
16:22:59 events=4 hidraw=1
16:23:00 events=4 hidraw=1
16:23:01 events=4 hidraw=1
16:23:02 events=4 hidraw=1
```
