# 2026-12-20 SSH 藍芽 D-Bus 介面 introspect

> 情境：經 SSH 於實機執行 `dbus-send` 讀取 D-Bus introspection 與 `GetManagedObjects`；僅讀取，未配對、未更動裝置或服務狀態。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（同本資料夾慣例；指令輸出未印出韌體版號）。
> 範圍：`/org/bluez/hci0` 的 `Adapter1`／`Media1` 介面清單與 `Media1` 完整宣告、`/org/bluez` 的介面清單、`GetManagedObjects` 物件路徑清單、Classic 鍵盤裝置路徑的介面清單與 `MediaControl1` 查詢。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：原始 transcript 因終端寬度折行，封存時接回單行；藍牙位址已遮罩（Classic 鍵盤 `dev_D1_XX_XX_XX_XX_72` 保留首尾 byte 以便與 SSOT §2 對照，其餘裝置位址全遮罩）。無金鑰或其他私人內容。

## 原始 transcript

```text
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.freedesktop.DBus.Introspectable.Introspect | grep 'interface name='
  <interface name="org.bluez.Adapter1">
  <interface name="org.bluez.Media1">
  <interface name="org.freedesktop.DBus.Properties">
  <interface name="org.freedesktop.DBus.Introspectable">
  <interface name="org.freedesktop.DBus.Peer">
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0 org.freedesktop.DBus.Introspectable.Introspect | sed -n '/org.bluez.Media1/,/<\/interface>/p'
  <interface name="org.bluez.Media1">
    <method name="RegisterEndpoint">
      <arg direction="in" type="o" name="endpoint"/>
      <annotation value="QVariantMap" name="org.qtproject.QtDBus.QtTypeName.In1"/>
      <arg direction="in" type="a{sv}" name="properties"/>
    </method>
    <method name="UnregisterEndpoint">
      <arg direction="in" type="o" name="endpoint"/>
    </method>
    <method name="RegisterPlayer">
      <arg direction="in" type="o" name="player"/>
      <annotation value="QVariantMap" name="org.qtproject.QtDBus.QtTypeName.In1"/>
      <arg direction="in" type="a{sv}" name="properties"/>
    </method>
    <method name="UnregisterPlayer">
      <arg direction="in" type="o" name="player"/>
    </method>
    <method name="RegisterApplication">
      <arg direction="in" type="o" name="root"/>
      <annotation value="QVariantMap" name="org.qtproject.QtDBus.QtTypeName.In1"/>
      <arg direction="in" type="a{sv}" name="options"/>
    </method>
    <method name="UnregisterApplication">
      <arg direction="in" type="o" name="root"/>
    </method>
  </interface>
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez org.freedesktop.DBus.Introspectable.Introspect | grep 'interface name='
  <interface name="com.kobo.bluetooth.BroadcastAgentManager1">
  <interface name="org.bluez.AgentManager1">
  <interface name="org.freedesktop.DBus.Properties">
  <interface name="org.freedesktop.DBus.Introspectable">
  <interface name="org.freedesktop.DBus.Peer">
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid / org.freedesktop.DBus.ObjectManager.GetManagedObjects | grep 'object path'
         object path "/org/bluez/hci0"
         object path "/org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX"
                     variant                         object path "/org/bluez/hci0"
         object path "/org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX"
                     variant                         object path "/org/bluez/hci0"
         object path "/org/bluez/hci0/dev_D1_XX_XX_XX_XX_72"
                     variant                         object path "/org/bluez/hci0"
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 org.freedesktop.DBus.Introspectable.Introspect | grep 'interface name='
  <interface name="org.bluez.Device1">
  <interface name="org.freedesktop.DBus.Properties">
  <interface name="org.freedesktop.DBus.Introspectable">
  <interface name="org.freedesktop.DBus.Peer">
[root@kobo ~]# dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez/hci0/dev_D1_XX_XX_XX_XX_72 org.freedesktop.DBus.Introspectable.Introspect | sed -n '/MediaControl1/,/<\/interface>/p'
[root@kobo ~]#
```

## 結果摘要

- `/org/bluez/hci0` 對外宣告 `org.bluez.Adapter1` 與 `org.bluez.Media1`（外加標準 D-Bus 介面）。
- `Media1` 宣告 `RegisterEndpoint`／`UnregisterEndpoint`、`RegisterPlayer`／`UnregisterPlayer`、`RegisterApplication`／`UnregisterApplication`，參數帶 `org.qtproject.QtDBus.QtTypeName.In1` annotation。
- `/org/bluez` 宣告 Kobo 自有的 `com.kobo.bluetooth.BroadcastAgentManager1` 與標準 `org.bluez.AgentManager1`。
- `GetManagedObjects` 的 `object path` 列出 `/org/bluez/hci0` 與三個 `/org/bluez/hci0/dev_*` 裝置路徑（此快照未見 GATT 子路徑）。
- Classic 鍵盤裝置路徑 `dev_D1_XX_XX_XX_XX_72` 只宣告 `org.bluez.Device1`（外加標準 D-Bus 介面）；查詢 `MediaControl1` 區段無輸出，該裝置路徑未宣告 `MediaControl1`。
