# 2026-12-22 `sickel` Session-Bus D-Bus Activation and Unexpected Reboot Capture

> Context: Live RNDIS SSH monitoring (`cat /dev/kmsg` + 2 s proc monitor + `tail -F /tmp/momoji.log`) caught an unexpected reboot while running Momoji, followed by read-only root-shell inspection of `sickel`'s parent PID, init scripts, `libnickel.so` symbols, and D-Bus service files.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (firmware not printed in output).
> Scope: `/dev/kmsg` reboot sequence triggered by `[30315:sickel]`, `sickel`/`sickel-launcher` `PPid` chain, `/etc/init.d/rcS` references, `libnickel.so.1.0.0` `SickelProxy` / `ScopedSickelDisable` symbols, `/usr/share/dbus-1/services/com.kobo.watchdog.Sickel.service`, and running `dbus-daemon` instances.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); operational guide in [rndis-ssh-debugging.md](../../rndis-ssh-debugging.md).
> Cleaning: Verbatim transcripts, LF line endings. No MACs, keys, passwords, or draft contents present.

## Summary

- **Reboot initiator confirmed in `/dev/kmsg`:** At monotonic `548.013s` (~80 s after `momoji` PID `30506` started and `nickel` PID `358` was stopped), `[30315:sickel]` logged `Disabling non-boot CPUs ...` followed by full device `shutdown`. Surrounding proc samples showed healthy memory (`MemAvailable: 360452 kB`), full battery (`100%`, `4193900 uV`), and non-spinning `btservice` (`tk=80`).
- **Process tree & init scripts:** `sickel` (`PPid: 932`) is launched by `sickel-launcher` (`PPid: 1`). `/etc/init.d/rcS` only removes `/mnt/onboard/.kobo/sickel_frozen` and starts `/usr/local/Kobo/hindenburg &`; no `inittab` or udev rule spawns `sickel`.
- **D-Bus session-bus activation:** `libnickel.so.1.0.0` exposes `SickelProxy::Ping()` (`QDBusPendingReply`) and `ScopedSickelDisable`. `/usr/share/dbus-1/services/com.kobo.watchdog.Sickel.service` (`Exec=/usr/local/Kobo/sickel-launcher.sh`) is registered on the session bus (`/bin/dbus-daemon --session`, PID `354`, alongside `--system` PID `355`).
- **Root cause of the reboot:** Killing `sickel` serially before `nickel` let `nickel` emit a `SickelProxy::Ping()` / `ScopedSickelDisable` D-Bus call during the `1.5–4.5 s` stop window, causing `dbus-daemon --session` to spawn a fresh `sickel` (PID `30315` vs boot-time `93x`), which then called `reboot(2)` ~80 s after `nickel` exited.

## Raw transcripts

### 1. `/dev/kmsg` lines 3133–3162 (`[30315:sickel]` shutdown sequence)

```text
6,3133,548013064,-;.(0)[30315:sickel]Disabling non-boot CPUs ...
6,3134,548013146,-;.(0)[30315:sickel]wlan CONNAC: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:CONNAC
6,3135,548013165,-;.(0)[30315:sickel]mtk_wmt 18002000.consys: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:18002000.consys
6,3136,548013189,-;.(0)[30315:sickel]helio-dvfsrc 10012000.dvfsrc: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:10012000.dvfsrc
6,3137,548013239,-;.(0)[30315:sickel]bd71828-pwrkey bd71828-pwrkey.6.auto: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:bd71828-pwrkey.6.auto
6,3138,548013248,-;.(0)[30315:sickel]gpio-keys gpio-keys: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:gpio-keys
6,3139,548013260,-;.(0)[30315:sickel]mmcblk mmc0:0001: shutdown
 SUBSYSTEM=mmc
 DEVICE=+mmc:mmc0:0001
6,3140,548017919,-;.(0)[30315:sickel]perfmgr perfmgr: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:perfmgr
6,3141,548017937,-;.(0)[30315:sickel]mtk-png 1500e000.png: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:1500e000.png
6,3142,548017947,-;.(0)[30315:sickel]mtk-jdec 15003000.jdec: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:15003000.jdec
6,3143,548017957,-;.(0)[30315:sickel]mtk-imgrz 15004000.imgrz: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:15004000.imgrz
6,3144,548017970,-;.(0)[30315:sickel]mtu3 11211000.usb: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:11211000.usb
6,3145,548017978,-;.(0)[30315:sickel]generic-adc-thermal thermal-sensor: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:thermal-sensor
6,3146,548017987,-;.(0)[30315:sickel]mt8512-cpufreq mt8512-cpufreq: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:mt8512-cpufreq
6,3147,548018027,-;.(0)[30315:sickel]hwtcon 14000000.hwtcon: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:14000000.hwtcon
6,3148,548018065,-;.(0)[30315:sickel]mt6577-auxadc 11001000.adc: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:11001000.adc
6,3149,548018074,-;.(0)[30315:sickel]mtk-smi-larb 15002000.larb: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:15002000.larb
6,3150,548018081,-;.(0)[30315:sickel]mtk-smi-larb 14003000.larb: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:14003000.larb
6,3151,548018089,-;.(0)[30315:sickel]mtk-smi-common 14002000.smi: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:14002000.smi
6,3152,548018099,-;.(0)[30315:sickel]extcon-usb-gpio extcon_iddig: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:extcon_iddig
6,3153,548018115,-;.(0)[30315:sickel]leds-gpio leds: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:leds
6,3154,548018133,-;.(0)[30315:sickel]mtk-msdc 11230000.mmc: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:11230000.mmc
6,3155,548018146,-;.(0)[30315:sickel]mtk-wdt 10007000.toprgu: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:10007000.toprgu
6,3156,548018158,-;.(0)[30315:sickel]sy7636_sensor sy7636-sns: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:sy7636-sns
6,3157,548018176,-;.(0)[30315:sickel]mtk-mdp 15007000.rdma: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:15007000.rdma
6,3158,548018184,-;.(0)[30315:sickel]bd71827-power bd71827-power.4.auto: shutdown
 SUBSYSTEM=platform
 DEVICE=+platform:bd71827-power.4.auto
6,3159,548018190,-;.(0)[30315:sickel]bd71827_power_shutdown-5120
6,3160,548018197,-;.(0)[30315:sickel]bd71827-power bd71827-power.4.auto: Change battery discharge rsense setting
 SUBSYSTEM=platform
 DEVICE=+platform:bd71827-power.4.auto
3,3161,548024103,-;.(0)[30315:sickel]bd71827-power bd71827-power.4.auto: Adjust Coulomb Counter by SW at Charge state change
 SUBSYSTEM=platform
 DEVICE=+platform:bd71827-power.4.auto
3,3162,548025494,-;.(0)[30315:sickel]bd71827-power bd71827-power.4.auto: CC_CCNTD = 109182976
 SUBSYSTEM=platform
 DEVICE=+platform:bd71827-power.4.auto
```

### 2. Root-shell Batch 1 (`ps`, `PPid`, `rcS` grep, `libnickel.so.1.0.0` symbols)

```text
[root@kobo ~]# ps | grep -E "sickel|fickel|hindenburg|nickel" | grep -v grep
  357 root      0:00 /usr/local/Kobo/hindenburg
  358 root      0:11 /usr/local/Kobo/nickel -platform kobo -skipFontLoad
  932 root      0:00 {sickel-launcher} /bin/sh /usr/local/Kobo/sickel-launcher.sh
  933 root      0:00 /usr/local/Kobo/sickel -platform kobo:noscreen
[root@kobo ~]# for p in $(pidof sickel) $(ps | awk '/sickel-launcher/ && !/awk/ {print $1}'); do echo "=== PID $p ===";
grep -E "^(Name|Pid|PPid):" /proc/$p/status 2>/dev/null; done
=== PID 933 ===
Name:   sickel
Pid:    933
PPid:   932
=== PID 932 ===
Name:   sickel-launcher
Pid:    932
PPid:   1
[root@kobo ~]# grep -nE "sickel|fickel|hindenburg" /etc/inittab /etc/init.d/rcS /etc/udev/rules.d/* /usr/local/Kobo/udev
/* 2>/dev/null
/etc/init.d/rcS:339:rm /mnt/onboard/.kobo/sickel_frozen
/etc/init.d/rcS:341:/usr/local/Kobo/hindenburg &
[root@kobo ~]# strings /usr/local/Kobo/libnickel.so.1.0.0 /usr/local/Kobo/hindenburg 2>/dev/null | grep -i sickel | head
 -n 30
_ZN19ScopedSickelDisableC1Ev
_ZN19ScopedSickelDisableD1Ev
_ZN9QtPrivate11QSlotObjectIM11SickelProxyF17QDBusPendingReplyIvvvvvvvvEvENS_4ListIIEEEvE4implEiPNS_15QSlotObjectBaseEP7QObjectPPvPb
_ZN9QtPrivate11QSlotObjectIM11SickelProxyF17QDBusPendingReplyIvvvvvvvvEvENS_4ListIJEEEvE4implEiPNS_15QSlotObjectBaseEP7QObjectPPvPb
_ZN11SickelProxy4PingEv
_ZN17SickelProxyFacadeC1EP7QObject
_ZN11SickelProxyD2Ev
_ZTV11SickelProxy
_ZN11SickelProxyD1Ev
_ZN11SickelProxyD0Ev
_ZNK11SickelProxy10metaObjectEv
_ZN11SickelProxy16staticMetaObjectE
_ZN11SickelProxyC2ERK7QStringS2_RK15QDBusConnectionP7QObject
_ZN11SickelProxyC1ERK7QStringS2_RK15QDBusConnectionP7QObject
_ZN11SickelProxy11qt_metacastEPKc
_ZN11SickelProxy11qt_metacallEN11QMetaObject4CallEiPPv
_ZTS11SickelProxy
_ZTI11SickelProxy
_ZNK19ScopedSickelDisable10metaObjectEv
_ZN19ScopedSickelDisable16staticMetaObjectE
_ZN19ScopedSickelDisableC2Ev
_ZTV19ScopedSickelDisable
_ZN19ScopedSickelDisableD2Ev
_ZN19ScopedSickelDisableD0Ev
_ZN19ScopedSickelDisable11qt_metacastEPKc
_ZN19ScopedSickelDisable11qt_metacallEN11QMetaObject4CallEiPPv
_ZTS19ScopedSickelDisable
_ZTI19ScopedSickelDisable
_ZN17SickelProxyFacadeD2Ev
_ZTV17SickelProxyFacade
```

### 3. Root-shell Batch 2 (D-Bus service file and `dbus-daemon` processes)

```text
[root@kobo ~]# grep -rn "sickel" /etc/dbus-1 /usr/share/dbus-1 2>/dev/null
/usr/share/dbus-1/services/com.kobo.watchdog.Sickel.service:3:Exec=/usr/local/Kobo/sickel-launcher.sh
[root@kobo ~]# ps | grep dbus | grep -v grep
  354 root      0:00 /bin/dbus-daemon --session --print-address --fork
  355 messageb  0:00 /bin/dbus-daemon --system
[root@kobo ~]#
```
