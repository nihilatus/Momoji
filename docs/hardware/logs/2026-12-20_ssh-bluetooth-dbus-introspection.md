# 2026-12-20 SSH Bluetooth D-Bus Introspection

> Context: Read-only `dbus-send` introspection and `GetManagedObjects` queries over SSH; no pairing or state changes.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (default test device; firmware not printed in output).
> Scope: `/org/bluez/hci0` interfaces (`Adapter1`, `Media1`) and full `Media1` declaration, `/org/bluez` interfaces, `GetManagedObjects` paths, Classic keyboard `Device1` interfaces, and `MediaControl1` check.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Wrapped lines rejoined; BT addresses redacted (`dev_D1_XX_XX_XX_XX_72` keeps first/last bytes). No keys or private data.

## Raw transcript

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

## Summary

- `/org/bluez/hci0` exposes `org.bluez.Adapter1` and `org.bluez.Media1` (plus standard D-Bus interfaces).
- `Media1` declares `RegisterEndpoint`/`UnregisterEndpoint`, `RegisterPlayer`/`UnregisterPlayer`, and `RegisterApplication`/`UnregisterApplication` (with `org.qtproject.QtDBus.QtTypeName.In1` annotations).
- `/org/bluez` exposes Kobo's `com.kobo.bluetooth.BroadcastAgentManager1` and standard `org.bluez.AgentManager1`.
- `GetManagedObjects` returned `/org/bluez/hci0` and three `/org/bluez/hci0/dev_*` paths (no GATT subpaths in this snapshot).
- Classic keyboard path `dev_D1_XX_XX_XX_XX_72` exposes only `org.bluez.Device1` (plus standard D-Bus interfaces); `MediaControl1` is absent.
