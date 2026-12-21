# 2026-12-21 Root Shell BT Daemon Lifecycle & CPU Ticks Across Power Toggle

> Context: Stock system (Nickel) running, read-only SSH capture within one boot: BT off idle (A1) -> BT on (A2) -> scanning with keyboard off (A3) -> Classic BR/EDR keyboard connected (A4; 2 failed attempts then 3rd succeeded) -> BT off (A5) -> off idle >1 min (A6). Another SSH session polled `/dev/input/event*` and `/dev/hidraw*` every 1 s (Section P).
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (`uptime` 3:12 at S0; `/dev/stpbt` already existed).
> Scope: Process PID stability across BT on/off (`wmt_launcher`, `mtkbtd-launcher.sh`, `mtkbtd`, `btservice`), `Threads`, `/proc/<pid>/stat` `utime+stime` ticks (3 s windows), and `event3`/`hidraw0` appearance time.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim transcripts; two paste-ahead echo fragments removed (before S0 `date` and A3 `ps`) and trailing SSH prompt/address stripped. No MACs, keyboard names, or keys. Missing polling seconds (16:21:29, 16:22:02, 16:22:37) preserved as-is.
> Limits: Stock reboot auto-enables Wi-Fi and BT, so no cold-boot BT-never-enabled baseline was captured. `getconf` is absent and `CONFIG_HZ` was not in archived config, so tick counts are unconverted (compare via 3 s deltas). Classic BR/EDR only; BLE mode not tested. High `load average` (~5.0) was unrelated to BT toggles and not investigated.

## Summary

- **PID stability:** `wmt_launcher` (998), `mtkbtd-launcher` (1500), `mtkbtd` (1501), and `btservice` (1503) kept identical PIDs across A1–A6; pairing spawned no new process.
- **Adapter state:** A1/A5/A6 `Powered=false`, `Discovering=false`. A2–A4 `Powered=true`, `Discovering=true` immediately on enable (no Powered-only steady state captured; `Discovering` stayed `true` while connected).
- **Threads:** `mtkbtd` stayed at 3; `btservice` scaled 11 (off) -> 18 (on/scanning) -> 19 (connected) -> 11 (off).
- **Input nodes:** `event3` and `/dev/hidraw0` appeared together at 16:22:42 (never transiently during the two earlier failed attempts) and vanished at A5.

| Stage | Time | Powered/Discovering | `mtkbtd` Threads | `btservice` Threads | `mtkbtd` tick (3 s) | `btservice` tick (3 s) | Input nodes |
| :--- | :--- | :--- | :--- | :--- | :--- | :--- | :--- |
| A1 off idle | 16:19:22 | false/false | 3 | 11 | 141→141 | 205→205 | event0–event2 |
| A2 BT on | 16:20:07 | true/true | 3 | 18 | 147→147 | 234→234 | event0–event2 |
| A3 scanning (KB off) | 16:20:57 | true/true | 3 | 18 | 183→183 | 254→254 | event0–event2 |
| A4 Classic connected | 16:23:18 | true/true | 3 | 19 | 209→210 | 303→304 | +event3, hidraw0 |
| A5 BT off | 16:24:00 | false/false | 3 | 11 | 213→213 | 312→312 | event0–event2 |
| A6 off idle >1m | 16:25:31 | false/false | 3 | 11 | 215→215 | 312→312 | event0–event2 |

- **Inter-stage tick deltas (transitions occur between windows):** A1→A2 `mtkbtd` +6 / `btservice` +29; A2→A3 +36 / +20; A3→A4 +26 / +49 (includes two failed attempts); A4→A5 +3 / +8; A5→A6 +2 / 0. Within steady 3 s windows `btservice` delta is 0 (connected idle +1).
- **Field check (Z):** Both `comm` names contain no spaces; fields `$14`/`$15` are `utime`/`stime`, both in `state=S`.

## Raw transcript (main)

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

## Raw transcript (Section P: 1 s input polling)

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
