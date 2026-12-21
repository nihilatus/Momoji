# 2026-12-21 Root Shell BT Bond Storage A/B & `Trusted` Reconnect Test

> Context: Stock system (Nickel) running, over SSH. Sections A and B are read-only inspections comparing a Nickel-paired bond (A, 17:10) and a maintainer-reported Momoji-paired bond (B, 17:18, `up 0 min`) to investigate an earlier one-off failure connecting a Momoji-paired keyboard from Nickel. Section C **mutates state** (`Properties.Set` on `Device1.Trusted`, plus UI disconnect/reconnect) on the Momoji bond.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852. Dual-mode Classic BR/EDR HID keyboard (no transport switch on device). Keyboard was powered off during A & B (`Connected=false`, cached `RSSI`), and powered on/typing during C.
> Scope: `bt_config.conf` bond section key sets and non-secret values (`LinkKeyType`, `PinLength`; key material never read/saved), two `GetManagedObjects` snapshots, and `Device1.Trusted` behavior across auto-connect, manual reconnect, and live toggle. UI notes (plain-text archive): available-device list shows raw MAC; stored-device list shows keyboard name and connected state.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: A & B transcripts verbatim (redacted); C includes commands with pasted output plus `###` markers for UI actions (the `Set Trusted=true` command output was not pasted back and is noted in sequence only). BT addresses redacted (keyboard keeps first/last bytes); local adapter name/address redacted; keyboard name preserved.
> Limits: Removal of Nickel's old bond between A and B is not in the transcript (B's provenance is maintainer-reported). Key material and `HidDescriptor` values were not compared. Association model during pairing was not captured.

## Summary

- **Identical bond schema:** Both A and B have the exact same 22 Classic-only keys (`LinkKeyType=4`, `PinLength=0`, `LinkKey`, `Hid*`; no LE `Ltk`/IRK fields). Only `Service` key ordering differed (serialization order).
- **D-Bus differences:** `Trusted` was `true` in A (Nickel-paired) and `false` in B (Momoji-paired), and no `Trusted` field exists inside the bond section. `RSSI` (`0` vs `-127`) and `hci0` `Discoverable`/`Discovering` (`false` vs `true`) also differed between A and B. `Name` was non-empty in both disconnected snapshots (vs `""` in connected snapshots; clearing trigger not established).
- **`Trusted` is not a `Connect()` gate (Section C):** Boot auto-connect worked and typed with `Trusted=false`. Toggling `Trusted` `true` -> `false` mid-session did not drop HID. After UI disconnect, manual connect succeeded and typed with `Trusted` still `false`.
- **Original failure did not reproduce:** Combined with identical bond storage, the earlier one-off Nickel connect failure (no D-Bus error captured) is treated as non-reproducible. Whether pre-`Pair()` `Trusted=true` matters for initial pairing was not isolated.

## Raw transcript (Section A: Nickel-paired bond, 17:10)

```text
[root@kobo ~]# echo '=== S0 state ==='; date '+%Y-%m-%d %H:%M:%S'; uptime
=== S0 state ===
2026-12-21 17:10:26
 17:10:26 up 2 min,  1 users,  load average: 4.62, 1.87, 0.69
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice' | grep -v grep; ls /dev/input/
 1078 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1079 root      0:00 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1081 root      0:00 /usr/bin/btservice
by-path  event0   event1   event2
[root@kobo ~]# echo '=== S1 section + key names only ==='
=== S1 section + key names only ===
[root@kobo ~]# awk '/^\[/{dev=$0} /^[A-Za-z]/{split($0,a,"="); k=a[1]; sub(/^[ \t]+/,"",k); sub(/[ \t]+$/,"",k); print d
ev" :: "k}' /data/misc/bluedroid/bt_config.conf
[Info] :: FileSource
[Info] :: TimeCreated
[Adapter] :: Address
[Adapter] :: LE_LOCAL_KEY_IRK
[Adapter] :: LE_LOCAL_KEY_IR
[Adapter] :: LE_LOCAL_KEY_DHK
[Adapter] :: Name
[Adapter] :: LE_LOCAL_KEY_ER
[Adapter] :: ScanMode
[d1:xx:xx:xx:xx:72] :: Timestamp
[d1:xx:xx:xx:xx:72] :: DevClass
[d1:xx:xx:xx:xx:72] :: DevType
[d1:xx:xx:xx:xx:72] :: AddrType
[d1:xx:xx:xx:xx:72] :: Name
[d1:xx:xx:xx:xx:72] :: Manufacturer
[d1:xx:xx:xx:xx:72] :: LmpVer
[d1:xx:xx:xx:xx:72] :: LmpSubVer
[d1:xx:xx:xx:xx:72] :: LinkKeyType
[d1:xx:xx:xx:xx:72] :: PinLength
[d1:xx:xx:xx:xx:72] :: LinkKey
[d1:xx:xx:xx:xx:72] :: HidAttrMask
[d1:xx:xx:xx:xx:72] :: HidSubClass
[d1:xx:xx:xx:xx:72] :: HidAppId
[d1:xx:xx:xx:xx:72] :: HidVendorId
[d1:xx:xx:xx:xx:72] :: HidProductId
[d1:xx:xx:xx:xx:72] :: HidVersion
[d1:xx:xx:xx:xx:72] :: HidCountryCode
[d1:xx:xx:xx:xx:72] :: HidSSRMaxLatency
[d1:xx:xx:xx:xx:72] :: HidSSRMinTimeout
[d1:xx:xx:xx:xx:72] :: HidDescriptor
[d1:xx:xx:xx:xx:72] :: Service
[root@kobo ~]# echo '=== S2 non-secret values only ==='
=== S2 non-secret values only ===
[root@kobo ~]# awk '/^\[/{dev=$0} /^(LinkKeyType|PinLength|Trusted|AddressType|Type|LtkType|KeyType|LegacyPairing)[ \t]*
=/{print dev" :: "$0}' /data/misc/bluedroid/bt_config.conf
[d1:xx:xx:xx:xx:72] :: LinkKeyType = 4
[d1:xx:xx:xx:xx:72] :: PinLength = 0
[root@kobo ~]# echo '=== S3 GetManagedObjects ==='
=== S3 GetManagedObjects ===
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=5000 --dest=com.kobo.mtk.bluedroid / org.freedesktop.DBu
s.ObjectManager.GetManagedObjects 2>&1
method return sender=:1.2 -> dest=:1.3 reply_serial=2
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
                     variant                         boolean false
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
                     variant                         string "MOBO K2TF83J"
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
```

## Raw transcript (Section B: Momoji-paired bond, 17:18)

```text
[root@kobo ~]# echo '=== S0 state ==='; date '+%Y-%m-%d %H:%M:%S'; uptime
=== S0 state ===
2026-12-21 17:18:59
 17:18:59 up 0 min,  1 users,  load average: 2.92, 0.77, 0.26
[root@kobo ~]# ps | grep -E 'mtkbtd|btservice' | grep -v grep; ls /dev/input/
 1030 root      0:00 {mtkbtd-launcher} /bin/sh /usr/local/Kobo/mtkbtd-launcher.sh
 1031 root      0:00 /usr/local/Kobo/mtkbtd -skipFontLoad -platform kobo:noscreen --debug
 1033 root      0:00 /usr/bin/btservice
by-path  event0   event1   event2
[root@kobo ~]# echo '=== S1 section + key names only ==='
=== S1 section + key names only ===
[root@kobo ~]# awk '/^\[/{dev=$0} /^[A-Za-z]/{split($0,a,"="); k=a[1]; sub(/^[ \t]+/,"",k); sub(/[ \t]+$/,"",k); print d
ev" :: "k}' /data/misc/bluedroid/bt_config.conf
[Info] :: FileSource
[Info] :: TimeCreated
[Adapter] :: Address
[Adapter] :: LE_LOCAL_KEY_IRK
[Adapter] :: LE_LOCAL_KEY_IR
[Adapter] :: LE_LOCAL_KEY_DHK
[Adapter] :: Name
[Adapter] :: LE_LOCAL_KEY_ER
[Adapter] :: ScanMode
[d1:xx:xx:xx:xx:72] :: Timestamp
[d1:xx:xx:xx:xx:72] :: DevClass
[d1:xx:xx:xx:xx:72] :: DevType
[d1:xx:xx:xx:xx:72] :: AddrType
[d1:xx:xx:xx:xx:72] :: Name
[d1:xx:xx:xx:xx:72] :: Manufacturer
[d1:xx:xx:xx:xx:72] :: LmpVer
[d1:xx:xx:xx:xx:72] :: LmpSubVer
[d1:xx:xx:xx:xx:72] :: Service
[d1:xx:xx:xx:xx:72] :: LinkKeyType
[d1:xx:xx:xx:xx:72] :: PinLength
[d1:xx:xx:xx:xx:72] :: LinkKey
[d1:xx:xx:xx:xx:72] :: HidAttrMask
[d1:xx:xx:xx:xx:72] :: HidSubClass
[d1:xx:xx:xx:xx:72] :: HidAppId
[d1:xx:xx:xx:xx:72] :: HidVendorId
[d1:xx:xx:xx:xx:72] :: HidProductId
[d1:xx:xx:xx:xx:72] :: HidVersion
[d1:xx:xx:xx:xx:72] :: HidCountryCode
[d1:xx:xx:xx:xx:72] :: HidSSRMaxLatency
[d1:xx:xx:xx:xx:72] :: HidSSRMinTimeout
[d1:xx:xx:xx:xx:72] :: HidDescriptor
[root@kobo ~]# echo '=== S2 non-secret values only ==='
=== S2 non-secret values only ===
[root@kobo ~]# awk '/^\[/{dev=$0} /^(LinkKeyType|PinLength|Trusted|AddressType|Type|LtkType|KeyType|LegacyPairing)[ \t]*
=/{print dev" :: "$0}' /data/misc/bluedroid/bt_config.conf
[d1:xx:xx:xx:xx:72] :: LinkKeyType = 4
[d1:xx:xx:xx:xx:72] :: PinLength = 0
[root@kobo ~]# echo '=== S3 GetManagedObjects ==='
=== S3 GetManagedObjects ===
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=5000 --dest=com.kobo.mtk.bluedroid / org.freedesktop.DBu
s.ObjectManager.GetManagedObjects 2>&1
method return sender=:1.1 -> dest=:1.3 reply_serial=2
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
                     variant                         boolean true
                  )
                  dict entry(
                     string "DiscoverableTimeout"
                     variant                         uint32 180
                  )
                  dict entry(
                     string "Discovering"
                     variant                         boolean true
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
         object path "/org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX"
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
                     variant                         string "XX:XX:XX:XX:XX:XX"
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
                     variant                         int16 21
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
                     variant                         boolean false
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
                     variant                         string "MOBO K2TF83J"
                  )
                  dict entry(
                     string "Paired"
                     variant                         boolean true
                  )
                  dict entry(
                     string "RSSI"
                     variant                         int16 -127
                  )
                  dict entry(
                     string "ServicesResolved"
                     variant                         boolean true
                  )
                  dict entry(
                     string "Trusted"
                     variant                         boolean false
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
[root@kobo ~]#
```

## Raw transcript (Section C: `Trusted` timeline; UI actions marked with `###`)

```text
### UI 開機後鍵盤已自動連線、可打字（維護者述明）
[root@kobo ~]# DEV=/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=3000 --dest=com.kobo.mtk.bluedroid $DEV org.freedesktop.
DBus.Properties.Get string:org.bluez.Device1 string:Trusted
method return sender=:1.1 -> dest=:1.4 reply_serial=2
   variant       boolean false
[root@kobo ~]#

### UI 連線中以 Properties.Set Trusted=true（指令輸出未貼回，依維護者述明仍可打字、畫面仍顯示連線）
### UI 中斷連線後手動點連線成功（此時 Trusted 為 true，維護者述明）
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=3000 --dest=com.kobo.mtk.bluedroid $DEV org.freedesktop.
DBus.Properties.Set string:org.bluez.Device1 string:Trusted variant:boolean:false
method return sender=:1.1 -> dest=:1.9 reply_serial=2
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=3000 --dest=com.kobo.mtk.bluedroid $DEV org.freedesktop.
DBus.Properties.Get string:org.bluez.Device1 string:Trusted
method return sender=:1.1 -> dest=:1.10 reply_serial=2
   variant       boolean false
[root@kobo ~]#

### UI 中斷連線後手動點連線成功、可打字（維護者述明）
[root@kobo ~]# dbus-send --system --print-reply --reply-timeout=3000 --dest=com.kobo.mtk.bluedroid $DEV org.freedesktop.
DBus.Properties.Get string:org.bluez.Device1 string:Trusted
method return sender=:1.1 -> dest=:1.11 reply_serial=2
   variant       boolean false
[root@kobo ~]#
```
