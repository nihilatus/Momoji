# 2026-12-20 Bluetooth Keyboard Test (Classic HID, MOBO)

> Context: Stock system (Nickel) running; captured over SSH.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (firmware version not printed in output; confirmed at archive time).
> Scope: Bluetooth kernel config, `GetManagedObjects` snapshots, `Adapter1` / `Device1` introspection, `bt_config.conf` non-secret fields, and HID sysfs/input state.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Operator notes: First scan showed hex MAC only; first pairing attempt timed out, second succeeded quickly. After forgetting and re-scanning, the keyboard name appeared; after forgetting again, the menu reverted to hex MAC.
> Cleaning: Command/output order preserved. BT addresses redacted (paired Classic keyboard keeps first/last bytes for forward/reversed `uniq` comparison); local adapter name redacted; `LE_LOCAL_KEY_*` and `LinkKey` values omitted; long `HidDescriptor` hex omitted. `LinkKeyType` was excluded at capture time by `grep -v -i 'LinkKey'` (not post-capture redaction); `LinkKeyType = 4` is directly captured in [bt-bond-storage-ab](2026-12-21_root-shell_bt-bond-storage-ab-and-trusted-reconnect-test.md).

# ==========================================
# Kobo Bluetooth / HID Debug Log (Cleaned)
# ==========================================

# 1. Check kernel config for BT / UHID / HID_GENERIC
[root@kobo ~]# zcat /proc/config.gz 2>/dev/null | grep -E 'CONFIG_BT=|CONFIG_UHID=|CONFIG_HID_GENERIC='
CONFIG_UHID=y
CONFIG_HID_GENERIC=y

# 2. Get managed Bluetooth objects (1st query - reply_serial=2, dest=:1.8)
[root@kobo ~]# dbus-send --system --print-reply \
>   --dest=com.kobo.mtk.bluedroid / \
>   org.freedesktop.DBus.ObjectManager.GetManagedObjects
method return sender=:1.2 -> dest=:1.8 reply_serial=2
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
                     variant                         string "<redacted-local-adapter>"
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
                     variant                         string "<redacted-local-adapter>"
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
         object path "/org/bluez/hci0/dev_XX_XX_XX_XX_XX_BF"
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
                     variant                         string "XX:XX:XX:XX:XX:BF"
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
                     variant                         uint32 7936
                  )
                  dict entry(
                     string "Connected"
                     variant                         boolean false
                  )
                  dict entry(
                     string "Icon"
                     variant                         string ""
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
                     variant                         boolean false
                  )
                  dict entry(
                     string "RSSI"
                     variant                         int16 17
                  )
                  dict entry(
                     string "ServicesResolved"
                     variant                         boolean false
                  )
                  dict entry(
                     string "Trusted"
                     variant                         boolean false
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
                     variant                         int16 -15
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

# 3. Introspect hci0 DBus interface (first 40 lines)
[root@kobo ~]# dbus-send --system --print-reply \
>   --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 \
>   org.freedesktop.DBus.Introspectable.Introspect | head -n 40
method return sender=:1.2 -> dest=:1.9 reply_serial=2
   string "<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.bluez.Adapter1">
    <method name="StartDiscovery"/>
    <method name="SetDiscoveryFilter">
      <arg direction="in" type="a{sv}" name="properties"/>
      <annotation value="QVariantMap" name="org.qtproject.QtDBus.QtTypeName.In0"/>
    </method>
    <method name="StopDiscovery"/>
    <method name="RemoveDevice">
      <arg direction="in" type="o" name="device"/>
    </method>
    <method name="GetDiscoveryFilters">
      <arg direction="out" type="as" name="filters"/>
    </method>
    <property access="read" type="s" name="Address"/>
    <property access="read" type="s" name="AddressType"/>
    <property access="read" type="s" name="Name"/>
    <property access="readwrite" type="s" name="Alias"/>
    <property access="read" type="u" name="Class">
      <annotation value="adapterClass" name="org.qtproject.QtDBus.PropertyGetter"/>
    </property>
    <property access="readwrite" type="b" name="Powered"/>
    <property access="readwrite" type="b" name="Discoverable"/>
    <property access="readwrite" type="u" name="DiscoverableTimeout"/>
    <property access="readwrite" type="b" name="Pairable"/>
    <property access="readwrite" type="u" name="PairableTimeout"/>
    <property access="read" type="b" name="Discovering"/>
    <property access="read" type="as" name="UUIDs"/>
    <property access="read" type="s" name="Modalias"/>
  </interface>
  <interface name="org.bluez.Media1">
    <method name="RegisterEndpoint">
      <arg direction="in" type="o" name="endpoint"/>
      <annotation value="QVariantMap" name="org.qtproject.QtDBus.QtTypeName.In1"/>
      <arg direction="in" type="a{sv}" name="properties"/>
    </method>
    <method name="UnregisterEndpoint">

# 4. Get managed Bluetooth objects (2nd query - reply_serial=2, dest=:1.11)
[root@kobo ~]# dbus-send --system --print-reply \
>   --dest=com.kobo.mtk.bluedroid / \
>   org.freedesktop.DBus.ObjectManager.GetManagedObjects
method return sender=:1.2 -> dest=:1.11 reply_serial=2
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
                     variant                         string "<redacted-local-adapter>"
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
                     variant                         string "<redacted-local-adapter>"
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
         object path "/org/bluez/hci0/dev_XX_XX_XX_XX_XX_B6"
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
                     variant                         string "XX:XX:XX:XX:XX:B6"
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
                     variant                         uint32 7936
                  )
                  dict entry(
                     string "Connected"
                     variant                         boolean false
                  )
                  dict entry(
                     string "Icon"
                     variant                         string ""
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
                     variant                         boolean false
                  )
                  dict entry(
                     string "RSSI"
                     variant                         int16 -79
                  )
                  dict entry(
                     string "ServicesResolved"
                     variant                         boolean false
                  )
                  dict entry(
                     string "Trusted"
                     variant                         boolean false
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
                     variant                         int16 -1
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

# 5. Dump bt_config.conf without LinkKey (secret key material removed)
[root@kobo ~]# grep -v -i 'LinkKey' /data/misc/bluedroid/bt_config.conf
[Info]
FileSource = Empty
TimeCreated = 2026-12-11 11:14:18

[Adapter]
Address = xx:xx:xx:xx:xx:xx
LE_LOCAL_KEY_IRK = <redacted>
LE_LOCAL_KEY_IR = <redacted>
LE_LOCAL_KEY_DHK = <redacted>
Name = <redacted-local-adapter>
LE_LOCAL_KEY_ER = <redacted>
ScanMode = 1

[d1:xx:xx:xx:xx:72]
Timestamp = 1797773936
DevClass = 9536
DevType = 1
AddrType = 0
Name = MOBO K2TF83J
Manufacturer = 305
LmpVer = 10
LmpSubVer = 8964
Service = 00001124-0000-1000-8000-00805f9b34fb 00000000-0000-1000-8000-00805f9b34fb
PinLength = 0
HidAttrMask = 33269
HidSubClass = 64
HidAppId = 2
HidVendorId = 1390
HidProductId = 4176
HidVersion = 283
HidCountryCode = 15
HidSSRMaxLatency = 792
HidSSRMinTimeout = 0
HidDescriptor = <omitted: HID report descriptor bytes>

# 6. Filter specific device from GetManagedObjects (empty output)
[root@kobo ~]# dbus-send --system --print-reply \
>   --dest=com.kobo.mtk.bluedroid / \
>   org.freedesktop.DBus.ObjectManager.GetManagedObjects | grep -A 25 'D1_XX_XX_XX_XX_72'
[root@kobo ~]# exit