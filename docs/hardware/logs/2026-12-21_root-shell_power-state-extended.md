# 2026-12-21 `/sys/power/state-extended` 唯讀查核

> 情境：維護者於實機 root shell 執行三項唯讀指令，未寫入該節點、未進行休眠操作。查核目的為確認 NTX vendor full-suspend flag 節點在 Clara BW 上的存在性與 kernel handler；背景為程式碼歷史追溯（`suspend_to_ram` 的寫入序列自 `kobo-JP-writer-deck` 的 `0cfe2fe` 起存在）。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（同本資料夾慣例；指令輸出未印出韌體版號）。
> 範圍：`/sys/power/state-extended` 的存在性、權限、目前讀回值，以及 `/proc/kallsyms` 中的 `state_extended_store`／`state_extended_show` symbol。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：指令與輸出依維護者貼上原文照錄，未改寫。無 MAC、金鑰或私人內容，無需遮罩。休眠／喚醒後的 `dmesg` 差異查核未執行（Momoji 啟動時無 Wi-Fi，無法及時擷取），留待日後補入。

## 原始 transcript

```text
[root@kobo ~]# ls -l /sys/power/state-extended
-rw-r--r--    1 root     root          4096 Dec 21 12:44 /sys/power/state-extended
[root@kobo ~]# cat /sys/power/state-extended
0
[root@kobo ~]# grep state_extended /proc/kallsyms
c01889c4 t state_extended_store
c0188c70 t state_extended_show
```

## 結果摘要

- 節點存在，權限 `-rw-r--r-- root:root`。
- `cat` 讀回 `0`（喚醒狀態下 flag 已清除）。
- `/proc/kallsyms` 同時列出 `state_extended_store` 與 `state_extended_show`，證實 kernel 內有對應 handler。
- 未驗證：flag 在 MT8110 上確切 gate 哪些子系統；休眠／喚醒循環的 `dmesg` 佐證尚未擷取。
