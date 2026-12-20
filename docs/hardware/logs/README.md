# 硬體證據日誌（原始快照）

本資料夾保存實機擷取的原始硬體／OS 證據快照（SSH transcript、`--probe-hw` 輸出等）。
硬體與 OS 事實的權威仍是 [Kobo Clara BW Hardware & OS Ground-Truth Spec](../kobo-clara-bw.md)；本資料夾不重複定義事實，只保留可追溯的原始紀錄。

- 除另有註明外，本資料夾所有紀錄皆來自維護者的唯一測試機：**Kobo Clara BW N365, FW 4.46.23852**。
- 公開前依[實機驗收矩陣 §2.3](../kobo-clara-bw-acceptance-matrix.md#23-日誌與隱私) 遮罩 MAC、裝置識別資訊、私人鍵盤名稱與真實原稿內容，並在索引列註明去識別範圍。
- transcript 原文不改寫；去重、遮罩等整理一律記在索引列。
- 檔名格式 `YYYY-MM-DD_<來源>_<範圍>.md`；純文字 Markdown、LF 行尾。

## 索引

| 檔案 | 日期 | 來源 | 範圍 | 整理 | 對應 SSOT |
| --- | --- | --- | --- | --- | --- |
| [2026-12-20_ssh-native-system_platform.md](2026-12-20_ssh-native-system_platform.md) | 2026-12-20 | 原生系統開啟中，經 SSH 連線擷取 | kernel／CPU 拓撲／記憶體／掛載／SSH 啟動條件 | 原稿 `df -h` 指令與輸出重複一次，已去重；無需去識別 | §1 Platform, OS & Filesystem |
