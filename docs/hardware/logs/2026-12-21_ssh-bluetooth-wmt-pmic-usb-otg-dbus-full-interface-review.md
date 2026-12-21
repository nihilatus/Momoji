# 2026-12-21 SSH Bluetooth / WMT / PMIC / USB OTG / D-Bus Full Interface Review

> Context: Stock system (Nickel) running; read-only SSH review of processes, config files, sysfs/DT, and D-Bus introspection.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (firmware not printed in output).
> Scope: `udevd` & BT/WMT daemons, `/etc/bluetooth` & `/data/misc/bluedroid`, WMT driver/tool paths, PMIC `power_supply` & Type-C, USB OTG `extcon`, and full introspection of `/`, `/org/bluez`, and Classic keyboard `Device1`.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Wrapped commands rejoined; stray paste-buffer chars before first `ps` removed; Classic keyboard path redacted to `dev_D1_XX_XX_XX_XX_72`. No keys or private data.

## Raw transcript

```text
[root@kobo ~]# echo "=== 1. /dev hotplug & BT/WMT process ==="
=== 1. /dev hotplug & BT/WMT process ===
[root@kobo ~]# ps | grep -E 'udev|mdev|mtkbtd|btservice|wmt' | grep -v grep
  204 root      0:01 /sbin/udevd -d
  983 root      0:00 /usr/bin/wmt_launcher -p /lib/firmware
  990 root      0:00 [mtk_wmtd]
  991 root      0:00 [mtk_wmtd_worker]
 1033 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1046 root      0:01 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1048 root      0:05 /usr/bin/btservice
[root@kobo ~]# echo -n "hotplug: "; cat /proc/sys/kernel/hotplug 2>&1
hotplug:
[root@kobo ~]#
[root@kobo ~]# echo ""

[root@kobo ~]# echo "=== 2. BT / WMT / PMIC / Type-C ==="
=== 2. BT / WMT / PMIC / Type-C ===
[root@kobo ~]# ls -la /etc/bluetooth /data/misc/bluedroid 2>&1
/data/misc/bluedroid:
total 16
drwxr-xr--    2 root     root          4096 Dec 21 00:13 .
drwxr-xr-x    5 root     root          4096 Dec 11 11:14 ..
-rw-rw----    1 root     root          1424 Dec 21 00:13 bt_config.bak
-rw-rw----    1 root     root          1424 Dec 21 00:13 bt_config.conf

/etc/bluetooth:
total 24
drwxrwxr-x    2 3018     3018          4096 Dec  8 23:16 .
drwxr-xr-x   19 root     root          4096 Dec 20 20:24 ..
-rw-rw-r--    1 3018     3018          2618 Oct 27 20:46 bt_did.conf
-rw-rw-r--    1 3018     3018          4829 Oct 27 20:46 bt_stack.conf
-rw-r--r--    1 root     root           193 Oct  3  2021 main.conf
[root@kobo ~]# ls -la /drivers/*/mt66xx/wmt_drv.ko /usr/bin/wmt_loader /usr/bin/wmt_launcher /usr/local/Kobo/mtkbtd-launcher.sh /proc/driver/wmt_dbg /dev/wmtWifi 2>&1
crw-rw----    1 root     root      155,   0 Dec 20 22:44 /dev/wmtWifi
-rw-rw-r--    1 3018     3018        961828 Oct 27 20:47 /drivers/mt8113t-ntx/mt66xx/wmt_drv.ko
-rw-rw-r--    1 root     root             0 Dec 21 00:13 /proc/driver/wmt_dbg
-rwxr-xr-x    1 3018     3018         19488 Oct 27 20:49 /usr/bin/wmt_launcher
-rwxr-xr-x    1 3018     3018          6216 Oct 27 20:49 /usr/bin/wmt_loader
-rwxrwxr-x    1 3018     3018           111 Oct 27 10:30 /usr/local/Kobo/mtkbtd-launcher.sh
[root@kobo ~]# ls -la /sys/class/power_supply/ /sys/class/typec 2>&1
ls: /sys/class/typec: No such file or directory
/sys/class/power_supply/:
total 0
drwxr-xr-x    2 root     root             0 Dec 20 22:44 .
drwxr-xr-x   60 root     root             0 Dec 20 22:44 ..
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 bd71827_ac -> ../../devices/platform/10019000.i2c/i2c-1/1-004b/bd71827-power.4.auto/power_supply/bd71827_ac
lrwxrwxrwx    1 root     root             0 Dec 20 22:44 bd71827_bat -> ../../devices/platform/10019000.i2c/i2c-1/1-004b/bd71827-power.4.auto/power_supply/bd71827_bat
[root@kobo ~]#
[root@kobo ~]# echo ""

[root@kobo ~]# echo "=== 3. USB OTG extcon ==="
=== 3. USB OTG extcon ===
[root@kobo ~]# ls -la /proc/device-tree/extcon_iddig 2>&1
total 0
drwxr-xr-x    2 root     root             0 Dec 21 00:13 .
drwxr-xr-x  109 root     root             0 Dec 20 22:44 ..
-r--r--r--    1 root     root            22 Dec 21 00:13 compatible
-r--r--r--    1 root     root             4 Dec 21 00:13 linux,phandle
-r--r--r--    1 root     root            13 Dec 21 00:13 name
-r--r--r--    1 root     root             4 Dec 21 00:13 phandle
[root@kobo ~]# echo -n "extcon0 state: "; cat /sys/class/extcon/extcon0/state 2>&1
extcon0 state: USB=0
USB_HOST=0
[root@kobo ~]#
[root@kobo ~]# echo ""

[root@kobo ~]# echo "=== 4. D-Bus Introspect (Root / bluez / Device1) ==="
=== 4. D-Bus Introspect (Root / bluez / Device1) ===
[root@kobo ~]# echo "--- [ / ] ---"
--- [ / ] ---
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid / org.freedesktop.DBus.Introspectable.Introspect
method return sender=:1.2 -> dest=:1.24 reply_serial=2
   string "<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="com.kobo.bluetooth.BluedroidManager1">
    <property access="readwrite" type="b" name="LimitedInquiry"/>
    <method name="On"/>
    <method name="Off"/>
  </interface>
  <interface name="org.freedesktop.DBus.ObjectManager">
    <method name="GetManagedObjects">
      <arg direction="out" type="a{oa{sa{sv}}}" name="objects"/>
      <annotation value="DBusManagerStruct" name="org.qtproject.QtDBus.QtTypeName.Out0"/>
    </method>
    <signal name="InterfacesAdded">
      <arg type="o" name="object"/>
      <arg type="a{sa{sv}}" name="interfaces"/>
      <annotation value="QVariantMapMap" name="org.qtproject.QtDBus.QtTypeName.In1"/>
    </signal>
    <signal name="InterfacesRemoved">
      <arg type="o" name="object"/>
      <arg type="as" name="interfaces"/>
    </signal>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="property_name" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="Set">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="property_name" type="s" direction="in"/>
      <arg name="value" type="v" direction="in"/>
    </method>
    <method name="GetAll">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="values" type="a{sv}" direction="out"/>
      <annotation name="org.qtproject.QtDBus.QtTypeName.Out0" value="QVariantMap"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect">
      <arg name="xml_data" type="s" direction="out"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="Ping"/>
    <method name="GetMachineId">
      <arg name="machine_uuid" type="s" direction="out"/>
    </method>
  </interface>
  <node name="org"/>
</node>
"
[root@kobo ~]# echo "--- [ /org/bluez ] ---"
--- [ /org/bluez ] ---
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez org.freedesktop.DBus.Introspectable.Introspect
method return sender=:1.2 -> dest=:1.25 reply_serial=2
   string "<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="com.kobo.bluetooth.BroadcastAgentManager1">
    <method name="RegisterAgent">
      <arg direction="in" type="o" name="agent"/>
      <arg direction="in" type="s" name="capability"/>
    </method>
    <method name="UnregisterAgent">
      <arg direction="in" type="o" name="agent"/>
    </method>
    <signal name="DisplayPinCode">
      <arg direction="out" type="o" name="device"/>
      <arg direction="out" type="s" name="pincode"/>
    </signal>
    <signal name="RequestConfirmation">
      <arg direction="out" type="o" name="device"/>
      <arg direction="out" type="u" name="passkey"/>
    </signal>
  </interface>
  <interface name="org.bluez.AgentManager1">
    <method name="RegisterAgent">
      <arg direction="in" type="o" name="agent"/>
      <arg direction="in" type="s" name="capability"/>
    </method>
    <method name="UnregisterAgent">
      <arg direction="in" type="o" name="agent"/>
    </method>
    <method name="RequestDefaultAgent">
      <arg direction="in" type="o" name="agent"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="property_name" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="Set">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="property_name" type="s" direction="in"/>
      <arg name="value" type="v" direction="in"/>
    </method>
    <method name="GetAll">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="values" type="a{sv}" direction="out"/>
      <annotation name="org.qtproject.QtDBus.QtTypeName.Out0" value="QVariantMap"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect">
      <arg name="xml_data" type="s" direction="out"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="Ping"/>
    <method name="GetMachineId">
      <arg name="machine_uuid" type="s" direction="out"/>
    </method>
  </interface>
  <node name="hci0"/>
</node>
"
[root@kobo ~]# echo "--- [ Device1 ] ---"
--- [ Device1 ] ---
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 org.freedesktop.DBus.Introspectable.Introspect
method return sender=:1.2 -> dest=:1.26 reply_serial=2
   string "<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.bluez.Device1">
    <method name="Disconnect"/>
    <method name="Connect"/>
    <method name="ConnectProfile">
      <arg direction="in" type="s" name="UUID"/>
    </method>
    <method name="DisconnectProfile">
      <arg direction="in" type="s" name="UUID"/>
    </method>
    <method name="Pair"/>
    <method name="CancelPairing"/>
    <property access="read" type="s" name="Address"/>
    <property access="read" type="s" name="Name"/>
    <property access="readwrite" type="s" name="Alias"/>
    <property access="read" type="u" name="Class">
      <annotation value="deviceClass" name="org.qtproject.QtDBus.PropertyGetter"/>
    </property>
    <property access="read" type="q" name="Appearance"/>
    <property access="read" type="s" name="Icon"/>
    <property access="read" type="b" name="Paired"/>
    <property access="readwrite" type="b" name="Trusted"/>
    <property access="readwrite" type="b" name="Blocked"/>
    <property access="read" type="b" name="LegacyPairing"/>
    <property access="read" type="n" name="RSSI"/>
    <property access="read" type="b" name="Connected"/>
    <property access="read" type="as" name="UUIDs"/>
    <property access="read" type="s" name="Modalias"/>
    <property access="read" type="o" name="Adapter"/>
    <property access="read" type="b" name="ServicesResolved"/>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="property_name" type="s" direction="in"/>
      <arg name="value" type="v" direction="out"/>
    </method>
    <method name="Set">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="property_name" type="s" direction="in"/>
      <arg name="value" type="v" direction="in"/>
    </method>
    <method name="GetAll">
      <arg name="interface_name" type="s" direction="in"/>
      <arg name="values" type="a{sv}" direction="out"/>
      <annotation name="org.qtproject.QtDBus.QtTypeName.Out0" value="QVariantMap"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect">
      <arg name="xml_data" type="s" direction="out"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="Ping"/>
    <method name="GetMachineId">
      <arg name="machine_uuid" type="s" direction="out"/>
    </method>
  </interface>
</node>
"
[root@kobo ~]#
```

## Summary

* **Hotplug & BT/WMT daemons:** `/sbin/udevd -d` (`/proc/sys/kernel/hotplug` empty), `wmt_launcher`, `[mtk_wmtd]`, `[mtk_wmtd_worker]`, `mtkbtd-launcher.sh`, `mtkbtd`, `btservice`.
* **Config & driver paths:** `/etc/bluetooth/` (`bt_did.conf`, `bt_stack.conf`, `main.conf`); `/data/misc/bluedroid/` (`bt_config.conf`, `bt_config.bak`); `/drivers/mt8113t-ntx/mt66xx/wmt_drv.ko`, `wmt_loader`, `wmt_launcher`, `/proc/driver/wmt_dbg`, `/dev/wmtWifi`.
* **PMIC & USB OTG:** `/sys/class/power_supply/` has `bd71827_ac` and `bd71827_bat`; `/sys/class/typec` absent; `/proc/device-tree/extcon_iddig` has `compatible`, `name`, `phandle`, `linux,phandle` (no `id-gpio`/`vbus-gpio`); `extcon0/state` is `USB=0`, `USB_HOST=0`.
* **D-Bus introspection:** `/` exposes `BluedroidManager1` and `ObjectManager`; `/org/bluez` `BroadcastAgentManager1` exposes `RegisterAgent`/`UnregisterAgent` plus `DisplayPinCode(o,s)` and `RequestConfirmation(o,u)` only (no `DisplayPasskey`/`Cancel`); `dev_D1_XX_XX_XX_XX_72` exposes `org.bluez.Device1`.