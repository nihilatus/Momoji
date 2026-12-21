# 2026-12-21 SSH Classic BT HID Keyboard Connected Snapshot (Session B)

> Context: Stock system (Nickel) running; Classic BR/EDR HID keyboard (`MOBO K2TF83J`) paired, connected, and typing. Read-only SSH snapshot of D-Bus, input/hidraw sysfs, and `dmesg`.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852.
> Scope: Full `GetManagedObjects`, `/dev/input/event3` & `/dev/hidraw0` sysfs (`name`/`phys`/`uniq`/`uevent`/capabilities), and `dmesg` `uhid`/`hid-generic` attach lines.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: BT addresses redacted (keyboard `D1:XX:XX:XX:XX:72`, reversed `uniq` `72:XX:XX:XX:XX:D1`; local adapter redacted). Removed stray `OBO'` echo fragment in B1; B4 `dmesg` output appended later from maintainer paste. `bt_config.conf` not read; no keys.

## Raw transcript

```text
[root@kobo ~]# echo '=== B1 GetManagedObjects (full snapshot) ==='
=== B1 GetManagedObjects (full snapshot) ===
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid / org.freedesktop.DBus.ObjectManager.GetMa
nagedObjects
method return sender=:1.2 -> dest=:1.30 reply_serial=2
   array [
      dict entry(
         object path "/org/bluez/hci0"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Address"
                     variant                         string "XX:XX:XX:XX:XX:XX"
                  )
                  dict entry(
                     string "AddressType"
                     variant                         string "public"
                  )
                  dict entry(
                     string "Alias"
                     variant                         string "REDACTED"
                  )
                  dict entry(
                     string "Class"
                     variant                         uint32 0
                  )
                  dict entry(
                     string "Discoverable"
                     variant                         boolean false
                  )
                  dict entry(
                     string "DiscoverableTimeout"
                     variant                         uint32 180
                  )
                  dict entry(
                     string "Discovering"
                     variant                         boolean false
                  )
                  dict entry(
                     string "Modalias"
                     variant                         string ""
                  )
                  dict entry(
                     string "Name"
                     variant                         string "REDACTED"
                  )
                  dict entry(
                     string "Pairable"
                     variant                         boolean true
                  )
                  dict entry(
                     string "PairableTimeout"
                     variant                         uint32 0
                  )
                  dict entry(
                     string "Powered"
                     variant                         boolean true
                  )
                  dict entry(
                     string "UUIDs"
                     variant                         array [
                        ]
                  )
               ]
            )
         ]
      )
      dict entry(
         object path "/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72"
         array [
            dict entry(
               string "org.bluez.Device1"
               array [
                  dict entry(
                     string "Adapter"
                     variant                         object path "/org/bluez/hci0"
                  )
                  dict entry(
                     string "Address"
                     variant                         string "D1:XX:XX:XX:XX:72"
                  )
                  dict entry(
                     string "Alias"
                     variant                         string ""
                  )
                  dict entry(
                     string "Appearance"
                     variant                         uint16 0
                  )
                  dict entry(
                     string "Blocked"
                     variant                         boolean false
                  )
                  dict entry(
                     string "Class"
                     variant                         uint32 9536
                  )
                  dict entry(
                     string "Connected"
                     variant                         boolean true
                  )
                  dict entry(
                     string "Icon"
                     variant                         string "input-keyboard"
                  )
                  dict entry(
                     string "LegacyPairing"
                     variant                         boolean false
                  )
                  dict entry(
                     string "Modalias"
                     variant                         string ""
                  )
                  dict entry(
                     string "Name"
                     variant                         string ""
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean true
                  )
                  dict entry(
                     string "RSSI"
                     variant                         int16 0
                  )
                  dict entry(
                     string "ServicesResolved"
                     variant                         boolean true
                  )
                  dict entry(
                     string "Trusted"
                     variant                         boolean true
                  )
                  dict entry(
                     string "UUIDs"
                     variant                         array [
                           string "00001124-0000-1000-8000-00805f9b34fb"
                           string "DEADBEEF-DEAD-BEEF-DEAD-BEEFDEADBEEF"
                        ]
                  )
               ]
            )
         ]
      )
   ]
[root@kobo ~]# echo '=== B2 input sysfs (all events; find MOBO eventN) ==='
=== B2 input sysfs (all events; find MOBO eventN) ===
[root@kobo ~]# ls -l /dev/input/ /dev/input/by-path/ /sys/class/hidraw/ /dev/hidraw* 2>&1
crw-rw----    1 root     root      242,   0 Dec 21 09:18 /dev/hidraw0

/dev/input/:
total 0
drwxr-xr-x    2 root     root           100 Dec 20 22:44 by-path
crw-r-----    1 root     root       13,  64 May 15  2025 event0
crw-r-----    1 root     root       13,  65 May 15  2025 event1
crw-r-----    1 root     root       13,  66 May 15  2025 event2
crw-r-----    1 root     root       13,  67 Dec 21 09:18 event3

/dev/input/by-path/:
total 0
lrwxrwxrwx    1 root     root             9 Dec 20 22:44 platform-2-0024-event -> ../event1
lrwxrwxrwx    1 root     root             9 Dec 20 22:44 platform-bd71828-pwrkey.6.auto-event -> ../event2
lrwxrwxrwx    1 root     root             9 Dec 20 22:44 platform-ntx_event0-event -> ../event0

/sys/class/hidraw/:
total 0
lrwxrwxrwx    1 root     root             0 Dec 21 09:19 hidraw0 -> ../../devices/virtual/misc/uhid/0005:056E:1050.0005/hidraw/hidraw0
[root@kobo ~]# for i in /sys/class/input/event*; do echo "== $i -> $(readlink $i)"; printf 'dev='; cat "$i/dev" 2>&1; pr
intf 'name='; cat "$i/device/name" 2>&1; printf 'phys='; cat "$i/device/phys" 2>&1; printf 'uniq='; cat "$i/device/uniq"
 2>&1; echo '-- uevent --'; cat "$i/device/uevent" 2>&1; done
== /sys/class/input/event0 -> ../../devices/platform/ntx_event0/input/input0/event0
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
== /sys/class/input/event1 -> ../../devices/platform/1001e000.i2c/i2c-2/2-0024/input/input1/event1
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
== /sys/class/input/event2 -> ../../devices/platform/10019000.i2c/i2c-1/1-004b/bd71828-pwrkey.6.auto/input/input2/event2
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
== /sys/class/input/event3 -> ../../devices/virtual/misc/uhid/0005:056E:1050.0005/input/input7/event3
dev=13:67
name=MOBO K2TF83J
phys=
uniq=72:XX:XX:XX:XX:D1
-- uevent --
PRODUCT=5/56e/1050/11b
NAME="MOBO K2TF83J"
PHYS=""
UNIQ="72:XX:XX:XX:XX:D1"
PROP=0
EV=12001b
KEY=1 0 0 0 0 0 0 400000 0 0 0 10003 2000007 ff9f387a d941d7ff febeffdf ffefffff ffffffff fffffffe
ABS=f00 0
MSC=10
LED=1f
MODALIAS=input:b0005v056Ep1050e011B-e0,1,3,4,11,14,k71,72,73,74,75,77,79,7A,7B,7C,7D,7E,7F,80,81,82,83,84,85,86,87,88,89,8A,8C,8E,8F,90,96,98,9B,9C,9E,9F,A1,A3,A4,A5,A6,AB,AC,AD,B0,B1,B2,B3,B4,B7,B8,B9,BA,BB,BC,BD,BE,BF,C0,C1,C2,D9,E0,E1,F0,176,240,ra28,29,2A,2B,m4,l0,1,2,3,4,sfw
[root@kobo ~]# for f in /sys/class/input/event*/device/capabilities/*; do printf '%s=' "$f"; cat "$f" 2>&1; done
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
/sys/class/input/event3/device/capabilities/abs=f00 0
/sys/class/input/event3/device/capabilities/ev=12001b
/sys/class/input/event3/device/capabilities/ff=0
/sys/class/input/event3/device/capabilities/key=1 0 0 0 0 0 0 400000 0 0 0 10003 2000007 ff9f387a d941d7ff febeffdf ffefffff ffffffff fffffffe
/sys/class/input/event3/device/capabilities/led=1f
/sys/class/input/event3/device/capabilities/msc=10
/sys/class/input/event3/device/capabilities/rel=0
/sys/class/input/event3/device/capabilities/snd=0
/sys/class/input/event3/device/capabilities/sw=0
[root@kobo ~]# echo '=== B3 hidraw device info ==='
=== B3 hidraw device info ===
[root@kobo ~]# for d in /sys/class/hidraw/*; do echo "== $d"; printf 'name='; cat "$d/device/name" 2>&1; printf 'uniq=';
 cat "$d/device/uniq" 2>&1; echo '-- uevent --'; cat "$d/device/uevent" 2>&1; done
== /sys/class/hidraw/hidraw0
name=cat: can't open '/sys/class/hidraw/hidraw0/device/name': No such file or directory
uniq=cat: can't open '/sys/class/hidraw/hidraw0/device/uniq': No such file or directory
-- uevent --
DRIVER=hid-generic
HID_ID=0005:0000056E:00001050
HID_NAME=MOBO K2TF83J
HID_PHYS=
HID_UNIQ=72:XX:XX:XX:XX:D1
MODALIAS=hid:b0005g0001v0000056Ep00001050
[root@kobo ~]# echo '=== B4 dmesg ==='
=== B4 dmesg ===
[root@kobo ~]# dmesg | grep -iE 'uhid|hid-generic|MOBO'
[ 2454.501825] .(0)[2209:kworker/0:0]input: MOBO K2TF83J as /devices/virtual/misc/uhid/0005:056E:1050.0003/input/input5
[ 2454.520629] .(0)[2209:kworker/0:0]hid-generic 0005:056E:1050.0003: input,hidraw0: BLUETOOTH HID v0.1b Keyboard [MOBO K2TF83J] on
[ 2454.520672] .(0)[2209:kworker/0:0]BOOTPROF:   2454520.666541:probe: probe=hid_device_probe drv=hid-generic(c0ddb2d8)    31.140692ms
[ 2464.668371] .(0)[2209:kworker/0:0]input: MOBO K2TF83J as /devices/virtual/misc/uhid/0005:056E:1050.0004/input/input6
[ 2464.678781] .(0)[2209:kworker/0:0]hid-generic 0005:056E:1050.0004: input,hidraw0: BLUETOOTH HID v0.1b Keyboard [MOBO K2TF83J] on
[ 3734.457840] .(0)[3310:kworker/0:3]input: MOBO K2TF83J as /devices/virtual/misc/uhid/0005:056E:1050.0005/input/input7
[ 3734.471605] .(0)[3310:kworker/0:3]hid-generic 0005:056E:1050.0005: input,hidraw0: BLUETOOTH HID v1.1b Keyboard [MOBO K2TF83J] on
[ 3734.471634] .(0)[3310:kworker/0:3]BOOTPROF:   3734471.630361:probe: probe=hid_device_probe drv=hid-generic(c0ddb2d8)    17.628308ms
[root@kobo ~]#
```

## Summary

* **D-Bus (B1):** `/org/bluez/hci0` is keyed as `org.bluez.Device1`. Keyboard `dev_D1_XX_XX_XX_XX_72`: `Class=9536`, `Name=""`, `Alias=""`, `Icon="input-keyboard"`, `Paired`/`Trusted`/`Connected=true`, `LegacyPairing=false`, `ServicesResolved=true`, `UUIDs=["00001124-...", "DEADBEEF-..."]`, `RSSI=0`.
* **Input (B2):** `/dev/input/event3` (`13:67`), sysfs `virtual/misc/uhid/0005:056E:1050.0005/input/input7`; `name=MOBO K2TF83J`, `phys=""`, `uniq=72:XX:XX:XX:XX:D1` (byte-reversed vs D-Bus `Address`).
* **Hidraw (B3):** `/dev/hidraw0` (`242:0`) has **no `name`/`uniq` sysfs files**; `uevent` contains `DRIVER=hid-generic`, `HID_NAME=MOBO K2TF83J`, `HID_PHYS=""`, `HID_UNIQ=72:XX:XX:XX:XX:D1`.
* **Dmesg (B4):** Three attach lines (`.0003`/`input5`, `.0004`/`input6`, `.0005`/`input7`); latest matches B2/B3.
