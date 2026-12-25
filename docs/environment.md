# Environment Variable Interface

`momoji/src/sys_util/env.rs` 的 `ENV_*` constants 與 `ENV_VAR_REGISTRY` 是 Rust／xtask process-environment 名稱的 SSOT。非測試 Rust code 不得直接寫 raw `MOMOJI_*` 字串；新增、改名或文件漏項會由 `repo_hygiene` 的 `env_names_use_registry_and_are_documented` 攔下。

## Boolean parsing

所有 boolean flag 接受 `1/0`、`true/false`、`yes/no`、`on/off`（忽略大小寫與前後空白）。`env_bool_checked()` 區分未設定、合法值與無效值；容錯 wrapper 遇到無效值會發出 `[env]` warning 並使用呼叫端預設。`MOMOJI_REQUIRE_REAL_ASSETS` 是例外：無效值會讓測試失敗，不得變成 skip opt-out。

## Runtime and test variables

| 名稱 | 型別／未設定預設 | 用途 |
| :--- | :--- | :--- |
| `MOMOJI_HOME` | path；正常啟動預設 `/mnt/onboard/.adds/momoji` | 設定、原稿、字典、資產與持久日誌的 base directory。明確設為空值會報錯；`--probe-wal` 必須另外指定絕對、非正式目錄及其子目錄的隔離 path。 |
| `MOMOJI_MANAGED_LAUNCHER` | bool；`false` | 表示由受管 launcher 啟動；目前控制 suspend 前的 `/tmp/momoji.log` 修剪。 |
| `MOMOJI_PERF_DEBUG` | bool；`false` | 啟用主迴圈與 display performance diagnostics。 |
| `MOMOJI_BT_DEBUG` | bool；`false` | 啟用 MTK Bluetooth 詳細診斷與 introspection dump。 |
| `MOMOJI_BT_POWER_OFF_ON_SUSPEND` | bool；`true` | suspend 時預設關閉 Bluetooth 電源（選用 6 s suspend ACK timeout），避免 MTK `connsys`／Bluedroid 跨 `mem` 休眠後射頻卡死；設為 `0`／`false` 僅供除錯 opt-out（4 s timeout）。 |
| `MOMOJI_INPUT_DEBUG` | bool；`false` | 記錄 input press／touch diagnostics，不輸出正文。 |
| `MOMOJI_TOUCH_DEV` | path；自動探測 | 將符合的 `/dev/input/eventN` 強制視為觸控裝置。 |
| `MOMOJI_TOUCH_SWAP_XY` | bool；依面板與 ABS range 自動判斷 | 覆寫觸控 X/Y 交換。 |
| `MOMOJI_TOUCH_MIRROR_X` | bool；依自動校正結果 | 覆寫觸控 X 鏡像。 |
| `MOMOJI_TOUCH_MIRROR_Y` | bool；`false` | 覆寫觸控 Y 鏡像。 |
| `MOMOJI_BRIGHTNESS_PATH` | path；自動偵測 | 覆寫 DualAxis brightness sysfs path。 |
| `MOMOJI_BRIGHTNESS_MAX` | positive integer；讀取 sibling max 或後端預設 | 覆寫 brightness raw 最大值。 |
| `MOMOJI_BRIGHTNESS_INVERTED` | bool；`false` | 覆寫 brightness raw 值是否反向。 |
| `MOMOJI_WARMTH_PATH` | path；無 DualAxis warmth override | 覆寫 warmth sysfs path；Clara BW 原生雙通道控制不經此節點。 |
| `MOMOJI_WARMTH_MAX` | positive integer；指定 path 時為 `10` | 覆寫 warmth raw 最大值。 |
| `MOMOJI_WARMTH_INVERTED` | bool；`true` | 覆寫 warmth raw 值是否反向。 |
| `MOMOJI_REQUIRE_REAL_ASSETS` | bool；`true` | Host real-asset tests 預設要求完整資產；設為 false 僅表示明確的 partial tests。 |

前光 path override 若無法驗證，該 axis 會停用且**不會改走另一條自動偵測 path**；log 會列出 `override active` 的實際值或 `override rejected` 的原因資訊。只設 max、未設對應 path 時也會警告該 max 不生效。觸控裝置 override 會報告 path 是否匹配，校正 bool override 則會列出最終 `swap_xy`／`mirror_x`／`mirror_y`。

## Launcher-private names

`MOMOJI_DETACHED` 只是 shell script re-exec guard，不由 Rust binary 讀取，因此不屬於 `ENV_VAR_REGISTRY`。`MOMOJI_DIR`、`MOMOJI_ARGS`、`ON_EXIT_ACTION`、`HB_INTERVAL` 等則是 script-local shell variables，也不是跨 process 的公開介面。
