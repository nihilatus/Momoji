# 2026-12-21 SSH 藍芽／WMT／PMIC／USB OTG 與 D-Bus 完整介面覆核

> 情境：原生系統（Nickel）開啟中，透過 SSH 連線進入裝置執行唯讀覆核；僅讀取程序、檔案、sysfs／DT 與 D-Bus introspection，未更動裝置或服務狀態。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（同本資料夾慣例；指令輸出未印出韌體版號）。
> 範圍：`/dev` hotplug（`udevd`）與 BT／WMT 背景程序、`/etc/bluetooth` 與 `/data/misc/bluedroid` 設定檔、WMT 驅動與工具路徑、PMIC `power_supply` 與 Type-C 節點、USB OTG `extcon` 狀態，以及 `com.kobo.mtk.bluedroid` 根路徑 `/`、`/org/bluez` 與 Classic 鍵盤 `Device1` 完整 D-Bus introspection。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：原始 transcript 因終端寬度折行之指令封存時接回單行；移除第一段 `ps` 輸出前混入的終端貼上緩衝區殘留字元；Classic 鍵盤裝置路徑已遮罩為 `dev_D1_XX_XX_XX_XX_72`（保留首尾 byte 以便與 SSOT §2 對照）；`reply_serial` 與 bus dest 編號照原文保留。無金鑰或其他私人內容。

## 原始 transcript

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

## 結果摘要

* **Hotplug 與 BT／WMT 程序**：背景運行 `/sbin/udevd -d`（`/proc/sys/kernel/hotplug` 為空），以及 `wmt_launcher`、`[mtk_wmtd]`、`[mtk_wmtd_worker]`、`mtkbtd-launcher.sh`、`mtkbtd`、`btservice`。
* **設定與驅動路徑**：`/etc/bluetooth/` 含 `bt_did.conf`、`bt_stack.conf`、`main.conf`；`/data/misc/bluedroid/` 含 `bt_config.conf` 與 `bt_config.bak`；WMT 驅動位於 `/drivers/mt8113t-ntx/mt66xx/wmt_drv.ko`，相關工具與節點（`wmt_loader`、`wmt_launcher`、`mtkbtd-launcher.sh`、`/proc/driver/wmt_dbg`、`/dev/wmtWifi`）均存在。
* **PMIC 與 USB OTG**：`/sys/class/power_supply/` 下為 `bd71827_ac` 與 `bd71827_bat`；`/sys/class/typec` 不存在；`/proc/device-tree/extcon_iddig` 僅含 `compatible`、`name`、`phandle`（無 `id-gpio`／`vbus-gpio`）；`extcon0/state` 為 `USB=0`、`USB_HOST=0`。
* **D-Bus Introspection**：
  * `/` 宣告 `com.kobo.bluetooth.BluedroidManager1`（`On`、`Off`、`LimitedInquiry`）與 `org.freedesktop.DBus.ObjectManager`。
  * `/org/bluez` 的 `com.kobo.bluetooth.BroadcastAgentManager1` 僅宣告 `RegisterAgent`、`UnregisterAgent` 與兩個訊號（`DisplayPinCode(o, s)`、`RequestConfirmation(o, u)`），不含 `DisplayPasskey` 或 `Cancel`。
  * `dev_D1_XX_XX_XX_XX_72` 宣告完整 `org.bluez.Device1` 方法與屬性（含 `Icon`、`LegacyPairing`、`Modalias`）。