# 2026-12-21 Root Shell BT Bond 儲存 A/B 對照與 `Trusted` 重新連線測試

> 情境：原生系統（Nickel）開啟中，維護者經 SSH 於 root shell 唯讀擷取；起因是維護者回報「在 Momoji 配對成功的鍵盤、在原生系統嘗試連線會失敗」（試驗次數少、失敗當下未採到錯誤）。為區分傳輸／金鑰類型差異與 `Trusted` 門檻，做同機 A/B：A 段為 Nickel 配對的 bond（17:10 採樣），B 段為維護者述明「這次是 Momoji 配對的」bond（17:18 採樣，`up 0 min`）；其後以 Momoji bond 在 Nickel 執行 `Trusted` 讀值與手動 Set／UI 中斷＋重連時序（C 段）。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（本資料夾其餘紀錄的預設機型／韌體）。鍵盤為雙模 Classic BR/EDR HID，本身無傳輸切換鈕（傳輸由 host 掃描決定）。A、B 兩段採樣時鍵盤皆關機（D-Bus `Connected=false`、`RSSI` 為存量值）；C 段時序中鍵盤開機連線、可打字。
> 範圍：兩份 bond 在 `/data/misc/bluedroid/bt_config.conf` 的 section 欄位集合與白名單非密值（`LinkKeyType`、`PinLength`；金鑰本體不讀取、不保存）、兩次 `GetManagedObjects` 快照，以及 `Device1.Trusted` 在自動連線、手動重連與連線中切換時的讀值變化。UI 附圖僅以文字描述記入摘要（本資料夾為純文字 Markdown）：可用裝置列表顯示裸 MAC，儲存裝置列表顯示鍵盤名稱與已連線狀態。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：A 段 transcript 照錄原文（僅遮罩，見下）；B 段依維護者貼上照錄；C 段僅收有貼回輸出的指令，UI 動作以 `###` 標記行記入，第二步 `Set Trusted=true` 的指令輸出未貼回，僅依維護者述明記入時序，不重建 transcript。藍牙位址已遮罩（鍵盤保留首尾 byte、其餘全遮），本機 adapter 名稱與位址全遮；終端寬度折行照原文保留。鍵盤名稱照既有封存慣例保留。
> 限制：移除 Nickel 側舊 bond 的操作步驟未於 transcript 記載，B 段 bond 歸屬依維護者述明；金鑰與 `HidDescriptor` 等值未採，儲存相等性僅及於欄位集合、白名單值與 D-Bus 屬性；配對當下的 association model 兩段皆未捕捉；原始連不上那次無錯誤文字、次數少，分類以本次覆核為準。

## 結果摘要

- **Bond 儲存無傳輸差異**：A、B 兩份 bond 的 section 欄位集合完全相同（22 欄），皆為 Classic-only（`LinkKeyType`、`PinLength`、`LinkKey`、`Hid*` 系列），無任何 LE 欄位（無 `Ltk`／IRK 類欄位）；`LinkKeyType=4`、`PinLength=0` 兩邊相同。唯一結構差異是 `Service` 欄位在檔案中的出現順序（A 段在末尾、B 段在 `LmpSubVer` 之後），屬序列化順序，不判為語意差異。
- **D-Bus 差異只有 `Trusted`**：兩段斷線快照的鍵盤屬性其餘相同（`Name` 有值、`Paired=true`、`LegacyPairing=false`、`UUIDs=[00001124, DEADBEEF…]`、`ServicesResolved=true`）；`Trusted` 在 A 段（Nickel 配）為 `true`、B 段（Momoji 配）為 `false`，且 bond section 內無 Trusted 欄位，持久化位置不在此 section 內（未定位）。`Name` 在兩段斷線快照皆有值，與先前連線中快照的 `Name=""` 對比，空值為狀態相依（確切清除時機未釘死）。
- **`Trusted` 非 Connect 門檻（C 段時序）**：開機自動連線且可打字時讀回 `false`；連線中 Set `true` 不影響既有連線；Set `false` 後 UI 中斷連線、手動點連線成功且可打字，連線後讀回仍為 `false`。即已配對 Classic HID 的 host-initiated 手動 `Connect`（Nickel 路徑）與自動連線皆不以 `Trusted=true` 為前提；在連線已建立時切換 `Trusted` 也不會中斷 HID。
- **原始互通失敗未複現**：Momoji bond 在 Nickel 手動連線成功，與 bond 儲存相等的事實合併判讀，原始「Momoji 配對後 Nickel 連不上」定性為不可複製／暫態例外（無當次錯誤證據），不據此改程式碼；`Pair()` 之前設定 `Trusted=true` 是否為初始配對接受的必要條件，本次未隔離維持現行做法（無害）。

## 原始 transcript（A 段：Nickel 配對 bond，17:10)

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

## 原始 transcript（B 段：Momoji 配對 bond，17:18)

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

## 原始 transcript（C 段：`Trusted` 時序，UI 動作以標記行記入）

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
