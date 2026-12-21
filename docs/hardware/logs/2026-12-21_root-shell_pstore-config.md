# 2026-12-21 pstore 存在性唯讀查核

> 情境：維護者於實機 root shell 執行兩項唯讀指令，未更動裝置或服務狀態。查核目的為確認 `/sys/fs/pstore/` 是否存在／掛載，以及 kernel 是否編譯 pstore 後端；背景為 `debug_momoji.sh` 黑盒子紀錄連續兩段 run 皆輸出 `(no pstore)`（見 [crash-repro sleep-cycle](2026-12-21_debug-momoji_crash-repro-sleep-cycle.md)）。
> 裝置／韌體：Kobo Clara BW N365, FW 4.46.23852（同本資料夾慣例；指令輸出未印出韌體版號）。
> 範圍：`/sys/fs/pstore` 的存在性、`/proc/mounts` 的 pstore 掛載，以及 `/proc/config.gz` 的 `CONFIG_PSTORE`／`CONFIG_RAMOOPS` 設定。
> 事實權威為[硬體 SSOT](../kobo-clara-bw.md)；本檔只保存原始證據，不重複定義事實。
> 整理：指令與輸出依維護者貼上原文照錄，未改寫。無 MAC、金鑰或私人內容，無需遮罩。

## 原始 transcript

```text
[root@kobo ~]# ls -ld /sys/fs/pstore; grep -i pstore /proc/mounts
ls: /sys/fs/pstore: No such file or directory
[root@kobo ~]# zcat /proc/config.gz | grep -E 'PSTORE|RAMOOPS'
# CONFIG_PSTORE is not set
[root@kobo ~]#
```

## 結果摘要

- `/sys/fs/pstore` 不存在（`No such file or directory`），非僅為空目錄。
- `grep -i pstore /proc/mounts` 無任何輸出，無 pstore 掛載。
- `/proc/config.gz` 僅回傳 `# CONFIG_PSTORE is not set` 一行，未回傳任何 `RAMOOPS` 行：kernel 未編譯 pstore 後端，手動掛載亦無法建立。
- 與黑盒子兩段 `(no pstore)` 紀錄一致；reboot 後的 kernel crash 痕跡無法自 pstore 取回。
