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
| [2026-12-20_kobo-bluetooth-cli-log-cleaned.md](2026-12-20_kobo-bluetooth-cli-log-cleaned.md) | 2026-12-20 | 原生系統（Nickel）開啟中，經 SSH 連線擷取 | Classic BR/EDR HID／`GetManagedObjects` 快照／`bt_config.conf` 名稱與服務欄位 | 保留指令與輸出順序；藍牙位址與本機 adapter 名稱已遮罩，`LE_LOCAL_KEY_*` 與金鑰材料不保存原值，`HidDescriptor` 長 hex 已省略；`LinkKeyType = 4` 由維護者另行確認並記於 SSOT，證據檔不保存其值 | §2 Bluetooth Architecture |
| [2026-12-20_ssh-bluetooth-agent-capabilities.md](2026-12-20_ssh-bluetooth-agent-capabilities.md) | 2026-12-20 | 原生系統開啟中，經 SSH 於實機執行 `dbus-send` 探測（未配對、未更動 Nickel Agent） | Agent capability 接受／拒絕矩陣 | 原始 transcript 因終端寬度折行已接回單行；無 MAC 或金鑰，無需遮罩 | §2 Bluetooth Architecture（Pitfall 6） |
| [2026-12-20_ssh-bluetooth-dbus-introspection.md](2026-12-20_ssh-bluetooth-dbus-introspection.md) | 2026-12-20 | 經 SSH 於實機執行 `dbus-send` introspect 與 `GetManagedObjects` 探測（僅讀取） | `/org/bluez/hci0` 的 `Adapter1`／`Media1`、`/org/bluez` 介面清單、物件路徑清單、Classic 鍵盤 `Device1` 介面清單與 `MediaControl1` 查詢 | 原始 transcript 折行已接回單行；藍牙位址已遮罩（Classic 鍵盤保留首尾 byte，其餘裝置全遮罩）；無金鑰或私人內容 | §2 Bluetooth Architecture |
| [2026-12-21_manual-recording_frontlight-brightness-warmth-matrix.md](2026-12-21_manual-recording_frontlight-brightness-warmth-matrix.md) | 2026-12-21（封存日；測量日期原始檔未記載） | 維護者手寫紀錄表（試算表 TSV 匯出），非 SSH transcript | LM3630A 前光：亮度 0／1／10／30／50／70／100% × 色溫階 0／1／3／5／7／10 的 `led`／`leda`／`ledb` 矩陣（42 列） | 原始 TSV 依 `brightness_pct`、`warmth_step` 遞增重排並改以英文字段名呈現，數值與備註原文未改；附錄保留原始順序與首列註記；無需去識別 | §4 Display, Frontlight, Power & Suspend |
| [2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md](2026-12-21_ssh-bluetooth-wmt-pmic-usb-otg-dbus-full-interface-review.md) | 2026-12-21 | 原生系統（Nickel）開啟中，經 SSH 連線唯讀覆核（僅讀取程序、檔案、sysfs／DT 與 D-Bus introspection，未更動裝置或服務狀態） | `/dev` hotplug（`udevd`）與 BT／WMT 背景程序、`/etc/bluetooth` 與 `/data/misc/bluedroid` 設定檔、WMT 驅動與工具路徑、PMIC `power_supply` 與 Type-C 節點、USB OTG `extcon` 狀態、`com.kobo.mtk.bluedroid` 根路徑 `/`、`/org/bluez` 與 Classic 鍵盤 `Device1` 完整 D-Bus introspection | 原始 transcript 因終端寬度折行已接回單行；移除第一段 `ps` 輸出前混入的終端貼上緩衝區殘留字元；Classic 鍵盤裝置路徑已遮罩為 `dev_D1_XX_XX_XX_XX_72`（保留首尾 byte 以便與 SSOT §2 對照）；`reply_serial` 與 bus dest 編號照原文保留；無金鑰或其他私人內容 | §2 Bluetooth Architecture, §4 Display, Frontlight, Power & Suspend, §5 USB OTG |
