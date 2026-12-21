# 2026-12-21 SSH Kernel Config / Power / Input Read-Only Review (Session A)

> Context: Stock system (Nickel) running; read-only SSH capture of `/proc/config.gz`, device-tree, and sysfs. Battery measured in two rounds: unplugged (`Discharging`) and plugged (`Charging`).
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (`uname -a` and `.kobo/version` in A0).
> Scope: Kernel config (BT/USB/UHID), USB DT `dr_mode`/`compatible`, suspend states, PMIC `power_supply`, backlight nodes, input sysfs (`event0`–`event2`, `by-path`, `uhid`/`uinput`).
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Paste-ahead command echo fragments removed in A0/A2/A4/A6 (outputs verbatim); `dr_mode`/`compatible` appended from maintainer paste same day. No MACs or keys.

## Raw transcript

```text
[root@kobo ~]# echo '=== A0 context ==='
=== A0 context ===
[root@kobo ~]# uname -a
Linux kobo 4.9.77 #1 SMP PREEMPT e5649aba8-20251107T154948-B1107155140 armv7l GNU/Linux
[root@kobo ~]# sed 's/^\(....\)[^,]*/\1-REDACTED/' /mnt/onboard/.kobo/version; echo
N365-REDACTED,4.9.77,4.46.23852,4.9.77,4.9.77,00000000-0000-0000-0000-000000000391
[root@kobo ~]# echo '=== A1 kernel config ==='
=== A1 kernel config ===
[root@kobo ~]# zcat /proc/config.gz 2>/dev/null | grep -E 'CONFIG_BT|CONFIG_UHID|CONFIG_HID_GENERIC|CO
NFIG_USB_HID|CONFIG_USB_XHCI|CONFIG_USB_MTU3'
# CONFIG_BT is not set
CONFIG_UHID=y
CONFIG_HID_GENERIC=y
CONFIG_USB_HID=y
# CONFIG_USB_HIDDEV is not set
CONFIG_USB_XHCI_HCD=y
# CONFIG_USB_XHCI_PLATFORM is not set
CONFIG_USB_XHCI_MTK=y
CONFIG_USB_MTU3=y
# CONFIG_USB_MTU3_HOST is not set
# CONFIG_USB_MTU3_GADGET is not set
CONFIG_USB_MTU3_DUAL_ROLE=y
# CONFIG_USB_MTU3_PLAT_PHONE is not set
# CONFIG_USB_MTU3_DEBUG is not set
# CONFIG_BTRFS_FS is not set
[root@kobo ~]# echo '=== A2 USB DT ==='
=== A2 USB DT ===
[root@kobo ~]# ls /proc/device-tree/*usb* 2>&1
/proc/device-tree/usb-phy@11cc0000:
#address-cells    clock-names       compatible        ranges            usb-phy@11c40000
#size-cells       clocks            name              status            usb-phy@11cc0000

/proc/device-tree/usb@11211000:
#address-cells       dr_mode              phys                 status
#size-cells          extcon               power-domains        xhci@11210000
clock-names          interrupts           ranges
clocks               mediatek,force_vbus  reg
compatible           name                 reg-names

/proc/device-tree/usb_plug:
compatible  name
[root@kobo ~]# for f in $(find /proc/device-tree -name dr_mode 2>/dev/null); do echo "== $f"; tr '\0'
'\n' < "$f"; echo; done
[root@kobo ~]# ls /sys/bus/i2c/devices/ 2>&1
0-0062  1-0036  1-004b  1-004c  2-0024  i2c-0   i2c-1   i2c-2
[root@kobo ~]# echo '=== A3 suspend ==='
=== A3 suspend ===
[root@kobo ~]# cat /sys/power/state
freeze mem
[root@kobo ~]# ls -ld /sys/power/mem_sleep 2>&1
ls: /sys/power/mem_sleep: No such file or directory
[root@kobo ~]# echo '=== A4 battery round1 (unplugged) ==='
=== A4 battery round1 (unplugged) ===
[root@kobo ~]# ls -l /sys/class/power_supply/bd71827_bat/ /sys/class/power_supply/bd71827_ac/ 2>&1
/sys/class/power_supply/bd71827_ac/:
total 0
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 device -> ../../../bd71827-power.4.auto
-r--r--r--    1 root     root          4096 Dec 20 22:44 online
drwxr-xr-x    2 root     root             0 Dec 20 22:44 power
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 subsystem -> ../../../../../../../../class/power_supply
-r--r--r--    1 root     root          4096 Dec 20 22:44 type
-rw-r--r--    1 root     root          4096 Dec 20 22:44 uevent
-r--r--r--    1 root     root          4096 Dec 20 22:44 voltage_now

/sys/class/power_supply/bd71827_bat/:
total 0
-r--r--r--    1 root     root          4096 Dec 20 22:44 batt_params
-r--r--r--    1 root     root          4096 Dec 20 22:44 capacity
-r--r--r--    1 root     root          4096 Dec 20 22:44 charge_full
-r--r--r--    1 root     root          4096 Dec 20 22:44 charge_full_design
-r--r--r--    1 root     root          4096 Dec 20 22:44 charge_now
-r--r--r--    1 root     root          4096 Dec 20 22:44 charge_type
-rw-r--r--    1 root     root          4096 Dec 20 22:44 charger_type
-rw-r--r--    1 root     root          4096 Dec 20 22:44 charging
-r--r--r--    1 root     root          4096 Dec 20 22:44 current_avg
-r--r--r--    1 root     root          4096 Dec 20 22:44 current_max
-r--r--r--    1 root     root          4096 Dec 20 22:44 current_now
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 device -> ../../../bd71827-power.4.auto
-rw-r--r--    1 root     root          4096 Dec 20 22:44 gauge
-r--r--r--    1 root     root          4096 Dec 20 22:44 health
-rw-r--r--    1 root     root          4096 Dec 20 22:44 moist
-rw-r--r--    1 root     root          4096 Dec 20 22:44 moist_force_powerctrl
-r--r--r--    1 root     root          4096 Dec 20 22:44 online
drwxr-xr-x    2 root     root             0 Dec 20 22:44 power
-r--r--r--    1 root     root          4096 Dec 20 22:44 present
-rw-r--r--    1 root     root          4096 Dec 20 22:44 register
-r--r--r--    1 root     root          4096 Dec 20 22:44 status
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 subsystem -> ../../../../../../../../class/power_supply
-r--r--r--    1 root     root          4096 Dec 20 22:44 technology
-r--r--r--    1 root     root          4096 Dec 20 22:44 temp
-r--r--r--    1 root     root          4096 Dec 20 22:44 type
-rw-r--r--    1 root     root          4096 Dec 20 22:44 uevent
-r--r--r--    1 root     root          4096 Dec 20 22:44 voltage_max
-r--r--r--    1 root     root          4096 Dec 20 22:44 voltage_min
-r--r--r--    1 root     root          4096 Dec 20 22:44 voltage_now
[root@kobo ~]# for n in bd71827_bat bd71827_ac; do echo "== $n"; for f in type present status capacity
 voltage_now current_now online; do printf '%s=' "$f"; cat /sys/class/power_supply/$n/$f 2>&1; done; d
one
== bd71827_bat
type=Battery
present=1
status=Discharging
capacity=91
voltage_now=4061900
current_now=-73094
online=1
== bd71827_ac
type=Mains
present=cat: can't open '/sys/class/power_supply/bd71827_ac/present': No such file or directory
status=cat: can't open '/sys/class/power_supply/bd71827_ac/status': No such file or directory
capacity=cat: can't open '/sys/class/power_supply/bd71827_ac/capacity': No such file or directory
voltage_now=10000
current_now=cat: can't open '/sys/class/power_supply/bd71827_ac/current_now': No such file or directory
online=0
[root@kobo ~]# echo '=== A5 backlight ==='
=== A5 backlight ===
[root@kobo ~]# ls -l /sys/class/backlight/ /sys/class/leds/ 2>&1
/sys/class/backlight/:
total 0
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 lm3630a_led -> ../../devices/platform/10019000.i2c/i2c-1/1-0036/backlight/lm3630a_led
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 lm3630a_leda -> ../../devices/platform/10019000.i2c/i2c-1/1-0036/backlight/lm3630a_leda
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 lm3630a_ledb -> ../../devices/platform/10019000.i2c/i2c-1/1-0036/backlight/lm3630a_ledb
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 mxc_msp430.0 -> ../../devices/platform/ntx_bl/backlight/mxc_msp430.0

/sys/class/leds/:
total 0
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 LED -> ../../devices/platform/leds/leds/LED
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 lcd-backlight -> ../../devices/platform/leds-mt65xx/leds/lcd-backlight
[root@kobo ~]# for d in /sys/class/backlight/*; do echo "== $d"; printf 'brightness='; cat "$d/brightn
ess" 2>&1; printf 'max_brightness='; cat "$d/max_brightness" 2>&1; done
== /sys/class/backlight/lm3630a_led
brightness=49
max_brightness=100
== /sys/class/backlight/lm3630a_leda
brightness=182
max_brightness=255
== /sys/class/backlight/lm3630a_ledb
brightness=173
max_brightness=255
== /sys/class/backlight/mxc_msp430.0
brightness=0
max_brightness=100
[root@kobo ~]# printf 'leds/lcd-backlight='; cat /sys/class/leds/lcd-backlight/brightness 2>&1
leds/lcd-backlight=0
[root@kobo ~]# echo '=== A6 input sysfs ==='
=== A6 input sysfs ===
[root@kobo ~]# ls -l /dev/input/ /dev/input/by-path/ 2>&1
/dev/input/:
total 0
drwxr-xr-x    2 root     root           100 Dec 20 22:44 by-path
crw-r-----    1 root     root       13,  64 May 15  2025 event0
crw-r-----    1 root     root       13,  65 May 15  2025 event1
crw-r-----    1 root     root       13,  66 May 15  2025 event2

/dev/input/by-path/:
total 0
lrwxrwxrwx    1 root     root             9 Dec 20 22:44 platform-2-0024-event -> ../event1
lrwxrwxrwx    1 root     root             9 Dec 20 22:44 platform-bd71828-pwrkey.6.auto-event -> ../event2
lrwxrwxrwx    1 root     root             9 Dec 20 22:44 platform-ntx_event0-event -> ../event0
[root@kobo ~]# ls -ld /dev/input/by-id 2>&1
ls: /dev/input/by-id: No such file or directory
[root@kobo ~]# for i in /sys/class/input/event*; do echo "== $i"; printf 'dev='; cat "$i/dev" 2>&1; pr
intf 'name='; cat "$i/device/name" 2>&1; printf 'phys='; cat "$i/device/phys" 2>&1; printf 'uniq='; ca
t "$i/device/uniq" 2>&1; echo '-- uevent --'; cat "$i/device/uevent" 2>&1; done
== /sys/class/input/event0
dev=13:64
name=gpio-keys
phys=gpio-keys/input0
uniq=
-- uevent --
PRODUCT=19/1/1/100
NAME="gpio-keys"
PHYS="gpio-keys/input0"
PROP=0
EV=100013
KEY=8 0
MSC=8
MODALIAS=input:b0019v0001p0001e0100-e0,1,4,14,kram3,lsfw
== /sys/class/input/event1
dev=13:65
name=cyttsp5_mt
phys=2-0024/input0
uniq=
-- uevent --
PRODUCT=0/0/0/0
NAME="cyttsp5_mt"
PHYS="2-0024/input0"
PROP=2
EV=f
KEY=421 0 0 0 0 0 0 100000 0 0 0
REL=0
ABS=ef30000 1000003
MODALIAS=input:b0000v0000p0000e0000-e0,1,2,3,k74,140,145,14A,ra0,1,18,30,31,34,35,36,37,39,3A,3B,mlsfw
== /sys/class/input/event2
dev=13:66
name=bd71828-pwrkey
phys=
uniq=
-- uevent --
PRODUCT=19/1/1/100
NAME="bd71828-pwrkey"
PROP=0
EV=13
KEY=100000 0 0 0
MSC=8
MODALIAS=input:b0019v0001p0001e0100-e0,1,4,k74,ram3,lsfw
[root@kobo ~]# for f in /sys/class/input/event*/device/capabilities/*; do printf '%s=' "$f"; cat "$f"
2>&1; done
/sys/class/input/event0/device/capabilities/abs=0
/sys/class/input/event0/device/capabilities/ev=100013
/sys/class/input/event0/device/capabilities/ff=0
/sys/class/input/event0/device/capabilities/key=8 0
/sys/class/input/event0/device/capabilities/led=0
/sys/class/input/event0/device/capabilities/msc=8
/sys/class/input/event0/device/capabilities/rel=0
/sys/class/input/event0/device/capabilities/snd=0
/sys/class/input/event0/device/capabilities/sw=0
/sys/class/input/event1/device/capabilities/abs=ef30000 1000003
/sys/class/input/event1/device/capabilities/ev=f
/sys/class/input/event1/device/capabilities/ff=0
/sys/class/input/event1/device/capabilities/key=421 0 0 0 0 0 0 100000 0 0 0
/sys/class/input/event1/device/capabilities/led=0
/sys/class/input/event1/device/capabilities/msc=0
/sys/class/input/event1/device/capabilities/rel=0
/sys/class/input/event1/device/capabilities/snd=0
/sys/class/input/event1/device/capabilities/sw=0
/sys/class/input/event2/device/capabilities/abs=0
/sys/class/input/event2/device/capabilities/ev=13
/sys/class/input/event2/device/capabilities/ff=0
/sys/class/input/event2/device/capabilities/key=100000 0 0 0
/sys/class/input/event2/device/capabilities/led=0
/sys/class/input/event2/device/capabilities/msc=8
/sys/class/input/event2/device/capabilities/rel=0
/sys/class/input/event2/device/capabilities/snd=0
/sys/class/input/event2/device/capabilities/sw=0
[root@kobo ~]# ls -l /dev/uhid /dev/uinput /dev/hidraw* 2>&1
ls: /dev/hidraw*: No such file or directory
crw-rw----    1 root     root       10, 239 May 15  2025 /dev/uhid
crw-rw----    1 root     root       10, 223 May 15  2025 /dev/uinput
[root@kobo ~]# echo '=== A4 battery round2 (plugged/charging) ==='
=== A4 battery round2 (plugged/charging) ===
[root@kobo ~]# for n in bd71827_bat bd71827_ac; do echo "== $n"; for f in type present status capacity
 voltage_now current_now online; do printf '%s=' "$f"; cat /sys/class/power_supply/$n/$f 2>&1; done; d
one
== bd71827_bat
type=Battery
present=1
status=Charging
capacity=91
voltage_now=4116000
current_now=383136
online=1
== bd71827_ac
type=Mains
present=cat: can't open '/sys/class/power_supply/bd71827_ac/present': No such file or directory
status=cat: can't open '/sys/class/power_supply/bd71827_ac/status': No such file or directory
capacity=cat: can't open '/sys/class/power_supply/bd71827_ac/capacity': No such file or directory
voltage_now=4795000
current_now=cat: can't open '/sys/class/power_supply/bd71827_ac/current_now': No such file or directory
online=2
[root@kobo ~]# tr '\0' '\n' < /proc/device-tree/usb@11211000/dr_mode; echo
otg
[root@kobo ~]# tr '\0' '\n' < /proc/device-tree/usb@11211000/compatible; echo
mediatek,mtu3
[root@kobo ~]#
```

## Summary

* **Kernel config (A1):** `# CONFIG_BT is not set`; `CONFIG_UHID=y`, `CONFIG_HID_GENERIC=y`; USB: `CONFIG_USB_HID=y`, `CONFIG_USB_XHCI_HCD=y`, `CONFIG_USB_XHCI_MTK=y`, `CONFIG_USB_MTU3=y`, `CONFIG_USB_MTU3_DUAL_ROLE=y` (`HOST`/`GADGET`/`DEBUG` unset).
* **USB DT (A2):** `/proc/device-tree/usb@11211000` has `dr_mode=otg`, `compatible=mediatek,mtu3`. I2C devices: `0-0062`, `1-0036`, `1-004b`, `1-004c`, `2-0024`.
* **Suspend (A3):** `/sys/power/state` is `freeze mem`; `/sys/power/mem_sleep` does not exist.
* **Battery / AC (A4):** `bd71827_bat`: discharging (`capacity=91`, `voltage_now=4061900` µV, `current_now=-73094` µA, `online=1`); charging (`voltage_now=4116000`, `current_now=383136`). `bd71827_ac`: unplugged `online=0`/`voltage_now=10000`, plugged `online=2`/`voltage_now=4795000`; exposes `type`/`online`/`voltage_now`/`uevent` (no `present`/`status`/`capacity`/`current_now`).
* **Backlight (A5):** `lm3630a_led` (`49`/100), `lm3630a_leda` (`182`/255), `lm3630a_ledb` (`173`/255), `mxc_msp430.0` (`0`/100); `leds/lcd-backlight` (`0`).
* **Input (A6):** Only `event0`–`event2` and `by-path/` (no `by-id`). `event0` (`gpio-keys`, `KEY=8 0`, **`capabilities/sw=0`** — no `EV_SW`/`SW_LID`), `event1` (`cyttsp5_mt`, advertises `KEY_POWER` `0x74`), `event2` (`bd71828-pwrkey`). `/dev/uhid` and `/dev/uinput` are `0660 root:root`; no `/dev/hidraw*` when no HID attached.
