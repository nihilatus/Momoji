# 2026-12-21 Root Shell `mtkbtd-launcher.sh` Process Tree & D-Bus Activation Check

> Context: Stock system (Nickel) running; read-only SSH check before addressing reported `btservice` spin/kill issues. PIDs (1500/1501/1503) match the earlier [power-toggle capture](2026-12-21_root-shell_btservice-daemon-lifecycle-across-power-toggle.md).
> Device/FW: Kobo Clara BW N365, FW 4.46.23852.
> Scope: Full `mtkbtd-launcher.sh`, `/proc/1500|1501|1503` `PPid`, `/usr/share/dbus-1/system-services/` listing, `com.kobo.mtk.bluedroid.service`, and `GetConnectionUnixProcessID` for `com.kobo.mtk.bluedroid`.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Verbatim transcripts; one incomplete duplicate prompt fragment removed at batch 2 start. Trailing prompt joined to `User=root` (no newline in file) preserved. No MACs, names, or keys.
> Limits: Point-in-time snapshot only (no spin/kill event captured). Absence of a loop excludes script-level respawn only; internal `mtkbtd` respawn of `btservice` and boot scripts (`/etc/init.d/rcS`) were not inspected.

## Summary

- `mtkbtd-launcher.sh` is two lines: sets `LD_LIBRARY_PATH` and execs `mtkbtd -skipFontLoad -platform kobo:noscreen --debug` in foreground — no loop, watchdog, or respawn.
- Process tree: PID 1 -> `sh` (1500) -> `mtkbtd` (1501) -> `btservice` (1503). `btservice` is a child of `mtkbtd`, explaining orphan persistence if `mtkbtd` crashes (crash itself not observed here).
- `com.kobo.mtk.bluedroid.service` (`Exec=/usr/local/Kobo/mtkbtd-launcher.sh`, `User=root`) converges on the same script as the running process tree (boot scripts such as `/etc/init.d/rcS` were not inspected).
- `mtkbtd` (1501) owns `com.kobo.mtk.bluedroid`, not `btservice` (1503). Note: `org.bluez.service` also exists in `system-services/` as an unused decoy (`# CONFIG_BT is not set`).

## Raw transcript (Batch 1: launcher, PPid, system-services list)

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

## Raw transcript (Batch 2: service file and bus-name owner)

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
