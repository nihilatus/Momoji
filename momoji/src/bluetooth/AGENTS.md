# AGENTS.md — `momoji/src/bluetooth` 藍牙模組規範

> 修改本目錄前，**必須先閱讀 [`docs/hardware/kobo-clara-bw.md` §2](../../../docs/hardware/kobo-clara-bw.md#2-bluetooth-architecture-mtk-bluedroid-over-system-d-bus)**。本模組面向 Kobo MTK Bluedroid（無核心 BlueZ），嚴禁套用標準桌機 BlueZ 假設。

## 1. D-Bus 刻意雙軌制（勿強行統一）

- `agent.rs`：使用純 Rust `zbus` 長駐匯出 Pairing Agent 並監聽／回送 D-Bus Signal。
- `mtk/`：控制指令刻意保留透過 `mtk/dbus_cli.rs` 呼叫外部 `dbus-send` 子行程，以便在 MTK Bluedroid 卡死時直接 `child.kill()` 實施硬逾時與合作式取消。**嚴禁將 `mtk/` 控制呼叫改寫為無法中途強制中斷的阻塞式 `zbus` 呼叫。**

## 2. MTK Bluedroid 軟體防呆紅線

- **禁止 raw HCI 與 `org.bluez`**：一律透過 **system** D-Bus 呼叫 `com.kobo.mtk.bluedroid`。
- **冷啟動 WMT 與 Wi-Fi 關閉保護**：`/dev/stpbt` 缺失時經 `mtk/radio.rs` 載入 WMT 並完成交握（會短暫寫入 `1` 到 `/dev/wmtWifi` 喚醒 connsys），**結束或失敗時必須透過 `WifiOffGuard` / 錯誤路徑寫回 `0` 確保 Wi-Fi 維持關閉**；若 `mtkbtd` 異常而 `btservice` 殘留導致 `Powered` 維持 `false`，停掉兩者後重試由 D-Bus 重新啟用。
- **`GetManagedObjects` 嚴格過濾**：過濾遠端裝置時必須嚴格要求物件路徑前綴為 `/org/bluez/hci0/dev_` **且後續不含 `/`**（排除被誤標在 `Device1` 下的 `/org/bluez/hci0` 及 GATT 子路徑）。
- **禁止依賴不可信屬性與不支援方法**：
  - 嚴禁以 `Device1.UUIDs`（實機常為 `[]`）過濾 HID 鍵盤、嚴禁等待 `ServicesResolved == true`、嚴禁依賴 `Appearance` 或 `Alias`、嚴禁呼叫不支援的 `ConnectProfile`。
  - 呼叫 `Pair()` 或 `Connect()` 前**必須先將 `Device1.Trusted` 設為 `true`**。
  - 須處理 `Pair()` 完成後 `Name` 被清空與 BLE RPA 切換為 Identity Address（新 MAC）的情況；顯示名稱解析順序固定為：非空 `Alias` → 非空 `Name` → 快取已知 `Name`（`known_names`）→ `Address`。
- **唯一真實就緒條件**：`Connected == true` **加上** 出現對應活體 `uhid`/`evdev` 鍵盤節點（本模組單向依賴 `input/`，不可引入反向依賴）。

## 3. Pairing Agent 與執行緒邊界

- **接管與匯出路徑**：Nickel 終止期間由 Momoji 接管 `com.kobo.bluetooth.Agent`，物件路徑必含大寫 `A` 的 **`/com/kobo/bluetooth/Agent`**，同時匯出 `org.bluez.Agent1` 與 `com.kobo.bluetooth.BroadcastAgent1`（收到 `BroadcastAgentManager1` 的 `RequestConfirmation` / `DisplayPinCode` 等 signal 後，依 UI 確認／繪製結果回送 `RequestConfirmed` / `DisplayedPinCode` 喚醒 Bluedroid）。
- **Capability 硬限制**：`RegisterAgent` **實機僅接受 `"DisplayYesNo"`**（改用 `"KeyboardDisplay"` 會註冊失敗）。
- **禁止 Nickel 死結**：嚴禁在 NickelMenu `cmd_output` 同步腳本中呼叫 Nickel 擁有的 Agent。
- **主執行緒零阻塞**：所有慢速 D-Bus 呼叫與有限次數重連狀態機必須隔離在背景 worker（`service.rs` / `reconnect.rs`），透過 `mpsc` 與主執行緒通訊。
