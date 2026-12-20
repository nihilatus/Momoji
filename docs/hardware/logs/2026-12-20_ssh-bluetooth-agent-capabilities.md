# 2026-12-20 SSH 藍芽 Agent capability 探測

> 情境：維護者經 SSH 於實機執行 `dbus-send` 探測，未進行裝置配對；每個 candidate 註冊後隨即以 `UnregisterAgent` 還原，未呼叫 `RequestDefaultAgent`，未更動 Nickel 的 Agent。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（同本資料夾慣例；指令輸出未印出韌體版號）。
> 範圍：`org.bluez.AgentManager1.RegisterAgent` 對五種 capability 字串（`DisplayOnly`、`DisplayYesNo`、`KeyboardOnly`、`NoInputNoOutput`、`KeyboardDisplay`）的接受／拒絕結果。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：原始 transcript 因終端寬度折行，封存時接回單行；`reply_serial` 與 bus dest 編號照原文保留。無 MAC、裝置識別資訊或私人內容，無需遮罩。

## 原始 transcript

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

## 結果摘要

- 五種 capability 中，僅 `DisplayYesNo` 的 `RegisterAgent` 回傳 `method return`。
- `DisplayOnly`、`KeyboardOnly`、`NoInputNoOutput`、`KeyboardDisplay` 皆回傳 `org.bluez.Error.InvalidArguments: capability not supported`。
- 五次 `UnregisterAgent` 皆回傳 `method return`。
