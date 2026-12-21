# 2026-12-20 SSH Bluetooth Agent Capability Probe

> Context: `dbus-send` probe over SSH on device; no pairing performed. Each candidate was immediately unregistered via `UnregisterAgent` without calling `RequestDefaultAgent` or altering Nickel's agent.
> Device/FW: Kobo Clara BW N365, FW 4.46.23852 (default test device; firmware not printed in output).
> Scope: `org.bluez.AgentManager1.RegisterAgent` acceptance/rejection for `DisplayOnly`, `DisplayYesNo`, `KeyboardOnly`, `NoInputNoOutput`, and `KeyboardDisplay`.
> Authority: [Hardware SSOT](../kobo-clara-bw.md); this file keeps raw evidence only.
> Cleaning: Wrapped lines rejoined; `reply_serial` and bus dest preserved. No MACs, identifiers, or secrets; no redaction needed.

## Raw transcript

```text
[root@kobo ~]# for cap in DisplayOnly DisplayYesNo KeyboardOnly NoInputNoOutput KeyboardDisplay; do p=/com/momoji/probe_$cap; echo "=== $cap ==="; dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez org.bluez.AgentManager1.RegisterAgent objpath:$p string:$cap; dbus-send --system --print-reply --dest=com.kobo.mtk.bluedroid /org/bluez org.bluez.AgentManager1.UnregisterAgent objpath:$p; done
=== DisplayOnly ===
Error org.bluez.Error.InvalidArguments: capability not supported
method return sender=:1.2 -> dest=:1.7 reply_serial=2
=== DisplayYesNo ===
method return sender=:1.2 -> dest=:1.8 reply_serial=2
method return sender=:1.2 -> dest=:1.9 reply_serial=2
=== KeyboardOnly ===
Error org.bluez.Error.InvalidArguments: capability not supported
method return sender=:1.2 -> dest=:1.11 reply_serial=2
=== NoInputNoOutput ===
Error org.bluez.Error.InvalidArguments: capability not supported
method return sender=:1.2 -> dest=:1.13 reply_serial=2
=== KeyboardDisplay ===
Error org.bluez.Error.InvalidArguments: capability not supported
method return sender=:1.2 -> dest=:1.15 reply_serial=2
```

## Summary

- Only `DisplayYesNo` returned `method return` from `AgentManager1.RegisterAgent`.
- `DisplayOnly`, `KeyboardOnly`, `NoInputNoOutput`, and `KeyboardDisplay` all failed with `org.bluez.Error.InvalidArguments: capability not supported`.
- All five `UnregisterAgent` calls returned `method return`.
